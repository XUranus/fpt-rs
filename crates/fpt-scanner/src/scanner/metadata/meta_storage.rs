//! # Metadata Storage System
//!
//! This module provides a high-performance, binary-based metadata storage system
//! for backup operations. It supports writing and reading serialized file and
//! directory metadata (`FileMeta` and `DirMeta`) in a structured, append-only format.
//!
//! The design consists of two layers:
//! - **`MetaFileWriter` / `MetaFileReader`**: Handle I/O for a single metadata file.
//! - **`MetaRepoWriter` / `MetaRepoReader`**: Manage a repository of multiple metadata
//!   files (e.g., `meta_0.dat`, `meta_1.dat`, ...) with automatic rollover based on size.
//!
//! All metadata records are stored in a **TLV (Tag-Length-Value)** format:
//! ```text
//! [tag: u8][length: u32 (LE)][payload: serialized struct]
//! ```
//! where `tag` distinguishes between directory (`TAG_DIR = 1`) and file (`TAG_FILE = 2`) entries.
//!
//! This system enables efficient random access to metadata via `MetaEntryLocator`,
//! which encodes the file ID and byte offset of a record within the repository.

use bincode::{deserialize, serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::filemeta::{DirMeta, FileMeta, FixedDirMeta, FixedFileMeta, XMeta};
use super::format::{ensure_header, read_header, META_MAGIC};

/// Maximum size (in bytes) of a single metadata file before rollover (2GB).
const MAX_FILE_SIZE: u32 = 2 * 1024 * 1024 * 1024;

/// Tag value indicating a `DirMeta` record.
const TAG_DIR: u8 = 1;

/// Tag value indicating a `FileMeta` record.
const TAG_FILE: u8 = 2;

/// Tag value indicating an `XMeta` record.
const TAG_XMETA: u8 = 3;

/// Tag for the new fixed-size FileMeta record.
const TAG_FILE_FIXED: u8 = 4;

/// Tag for the new fixed-size DirMeta record.
const TAG_DIR_FIXED: u8 = 5;

/// A locator that uniquely identifies a metadata entry in the repository.
///
/// Encodes `(file_id, offset)` where:
/// - `file_id` is the numeric ID of the metadata file (e.g., `0` for `meta_0.dat`)
/// - `offset` is the byte offset within that file where the record starts.
pub type MetaEntryLocator = (u32, u32);

const META_SHARD_BITS: u32 = 16;
const META_SEGMENT_MASK: u32 = (1 << META_SHARD_BITS) - 1;

/// Encode a metadata file id from `(writer_shard, segment_id)`.
pub fn encode_meta_file_id(writer_shard: u16, segment_id: u16) -> u32 {
    ((writer_shard as u32) << META_SHARD_BITS) | segment_id as u32
}

/// Decode a metadata file id into `(writer_shard, segment_id)`.
pub fn decode_meta_file_id(file_id: u32) -> (u16, u16) {
    (
        (file_id >> META_SHARD_BITS) as u16,
        (file_id & META_SEGMENT_MASK) as u16,
    )
}

/// Build the on-disk metadata file path for a metadata file id.
pub fn meta_file_path(base_dir: &Path, file_id: u32) -> PathBuf {
    let (writer_shard, segment_id) = decode_meta_file_id(file_id);
    base_dir.join(format!("meta_{writer_shard}_{segment_id}.dat"))
}

/// Writer for a single metadata file in TLV (Tag-Length-Value) format.
///
/// Records are appended sequentially. Each record consists of:
/// - 1-byte tag (`TAG_DIR` or `TAG_FILE`)
/// - 4-byte little-endian payload length
/// - Variable-length serialized payload (via `bincode`)
///
/// Not thread-safe. Use external synchronization if shared across threads.
pub struct MetaFileWriter {
    /// Path to the metadata file.
    #[allow(dead_code)]
    path: PathBuf,
    /// Buffered writer to reduce syscalls.
    fwriter: BufWriter<File>,
    /// Current write offset (in bytes).
    offset: u32,
}

impl MetaFileWriter {
    /// Opens a new or existing metadata file for appending.
    ///
    /// If the file exists, writing continues at the end.
    pub fn open<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        ensure_header(&mut file, &META_MAGIC)?;
        let offset = file.metadata()?.len();
        if offset > u32::MAX as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "metadata file exceeds u32 offset range",
            ));
        }
        Ok(Self {
            path: path.as_ref().to_path_buf(),
            fwriter: BufWriter::new(file),
            offset: offset as u32,
        })
    }

    /// Returns the current size of the file (in bytes).
    pub fn size(&self) -> u32 {
        self.offset
    }

    /// Writes a `DirMeta` record and returns its starting offset.
    pub fn write_dirmeta(&mut self, dir: &DirMeta) -> io::Result<u32> {
        let payload = serialize(dir).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Serialization failed: {}", e),
            )
        })?;
        let offset = self.offset;
        self.write_entry(TAG_DIR, &payload)?;
        Ok(offset)
    }

    /// Writes a `FileMeta` record and returns its starting offset.
    pub fn write_filemeta(&mut self, file: &FileMeta) -> io::Result<u32> {
        let payload = serialize(file).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Serialization failed: {}", e),
            )
        })?;
        let offset = self.offset;
        self.write_entry(TAG_FILE, &payload)?;
        Ok(offset)
    }

    /// Writes an `XMeta` record and returns its starting offset.
    pub fn write_xmeta(&mut self, xmeta: &XMeta) -> io::Result<u32> {
        let payload = serialize(xmeta).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Serialization failed: {}", e),
            )
        })?;
        let offset = self.offset;
        self.write_entry(TAG_XMETA, &payload)?;
        Ok(offset)
    }

    /// Writes a fixed-size `FileMeta` record.
    pub fn write_fixed_filemeta(&mut self, meta: &FixedFileMeta) -> io::Result<u32> {
        let offset = self.offset;
        self.write_entry(TAG_FILE_FIXED, &meta.encode())?;
        Ok(offset)
    }

    /// Writes a fixed-size `DirMeta` record.
    pub fn write_fixed_dirmeta(&mut self, meta: &FixedDirMeta) -> io::Result<u32> {
        let offset = self.offset;
        self.write_entry(TAG_DIR_FIXED, &meta.encode())?;
        Ok(offset)
    }

    /// Writes a raw TLV record to the file.
    fn write_entry(&mut self, tag: u8, payload: &[u8]) -> io::Result<()> {
        let record_size = 1 + 4 + payload.len();
        assert!(record_size <= u32::MAX as usize, "Record too large");

        self.fwriter.write_all(&[tag])?;
        self.fwriter
            .write_all(&(payload.len() as u32).to_le_bytes())?;
        self.fwriter.write_all(payload)?;
        self.offset += record_size as u32;
        Ok(())
    }

    /// Flushes all buffered data to disk.
    pub fn flush(&mut self) -> io::Result<()> {
        self.fwriter.flush()
    }
}

/// Writer for a repository of metadata files with automatic rollover.
///
/// Manages multiple `meta_<id>.dat` files in a base directory. When a file
/// reaches the configured maximum size (or the default `MAX_FILE_SIZE`),
/// it automatically rolls over to a new file.
///
/// Not thread-safe. Use external synchronization if needed.
pub struct MetaRepoWriter {
    /// Base directory containing metadata files.
    base_dir: PathBuf,
    /// Writer shard that owns this metadata repo writer.
    writer_shard: u16,
    /// Maximum size per metadata file (in bytes). Uses `MAX_FILE_SIZE` if `None`.
    max_size: Option<u32>,
    /// Current active writer.
    current_writer: MetaFileWriter,
    /// Segment id within the current writer shard.
    current_segment_id: u16,
}

impl MetaRepoWriter {
    /// Initializes a new metadata repository.
    ///
    /// Creates the base directory if it doesn't exist and opens the first metadata file (`meta_0.dat`).
    pub fn new<P: AsRef<Path>>(base_dir: P, writer_shard: u16) -> io::Result<Self> {
        let base_dir = base_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&base_dir)?;

        let current_segment_id = 0;
        let dat_path = meta_file_path(
            &base_dir,
            encode_meta_file_id(writer_shard, current_segment_id),
        );
        let current_writer = MetaFileWriter::open(dat_path)?;

        Ok(Self {
            base_dir,
            writer_shard,
            max_size: None,
            current_writer,
            current_segment_id,
        })
    }

    /// Sets the maximum size (in bytes) for each metadata file.
    pub fn max_size(mut self, max_size: u32) -> Self {
        self.max_size = Some(max_size);
        self
    }

    /// Returns the path of the currently active metadata file.
    fn current_file_path(&self) -> PathBuf {
        meta_file_path(
            &self.base_dir,
            encode_meta_file_id(self.writer_shard, self.current_segment_id),
        )
    }

    fn current_file_id(&self) -> u32 {
        encode_meta_file_id(self.writer_shard, self.current_segment_id)
    }

    /// Checks if a new metadata file should be started based on available space.
    fn check_room(&mut self, needed: u32) -> io::Result<()> {
        let max_size = self.max_size.unwrap_or(MAX_FILE_SIZE);
        if self.current_writer.size() + needed > max_size {
            self.current_writer.flush()?;
            self.current_segment_id += 1;
            let new_path = self.current_file_path();
            self.current_writer = MetaFileWriter::open(new_path)?;
        }
        Ok(())
    }

    /// Writes a `DirMeta` and returns its locator in the repository.
    pub fn write_dirmeta(&mut self, dirmeta: &DirMeta) -> io::Result<MetaEntryLocator> {
        let (mut fixed, xmeta) = dirmeta.split_xmeta();
        let needed = 1
            + 4
            + bincode::serialized_size(&xmeta).unwrap_or(4096) as u32
            + 1
            + 4
            + bincode::serialized_size(&fixed).unwrap_or(4096) as u32;
        self.check_room(needed)?;
        let xmeta_offset = self.current_writer.write_xmeta(&xmeta)?;
        fixed.xmeta = Some((self.current_file_id(), xmeta_offset));
        let offset = self.current_writer.write_fixed_dirmeta(&fixed.to_fixed())?;
        Ok((self.current_file_id(), offset))
    }

    /// Writes a `FileMeta` and returns its locator in the repository.
    pub fn write_filemeta(&mut self, filemeta: &FileMeta) -> io::Result<MetaEntryLocator> {
        let (mut fixed, xmeta) = filemeta.split_xmeta();
        let needed = 1
            + 4
            + bincode::serialized_size(&xmeta).unwrap_or(4096) as u32
            + 1
            + 4
            + bincode::serialized_size(&fixed).unwrap_or(4096) as u32;
        self.check_room(needed)?;
        let xmeta_offset = self.current_writer.write_xmeta(&xmeta)?;
        fixed.xmeta = Some((self.current_file_id(), xmeta_offset));
        let offset = self
            .current_writer
            .write_fixed_filemeta(&fixed.to_fixed())?;
        Ok((self.current_file_id(), offset))
    }
}

// --- Reader (separate from writer to allow concurrent read-only access) ---

/// Enum representing a deserialized metadata variant.
#[derive(Debug)]
pub enum MetaVariant {
    /// A directory metadata entry.
    Dir(DirMeta),
    /// A file metadata entry.
    File(FileMeta),
    /// A fixed-size file metadata record.
    FixedFile(FixedFileMeta),
    /// A fixed-size directory metadata record.
    FixedDir(FixedDirMeta),
    /// Variable-length metadata.
    XMeta(XMeta),
}

/// Reader for a single metadata file supporting random access by offset.
pub struct MetaFileReader {
    /// Path to the metadata file (for diagnostics).
    #[allow(dead_code)]
    path: PathBuf,
    /// Underlying file handle.
    file: File,
}

impl MetaFileReader {
    /// Opens a metadata file for reading.
    pub fn new<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut file = File::open(&path)?;
        // Validate version when a header is present. Offsets stored in
        // locators are absolute file offsets, so no adjustment is needed.
        let _ = read_header(&mut file, &META_MAGIC)?;
        Ok(Self { path, file })
    }

    /// Reads and deserializes a metadata record at the given byte offset.
    pub fn get_meta(&mut self, offset: u32) -> io::Result<MetaVariant> {
        self.file.seek(SeekFrom::Start(offset as u64))?;

        let mut tag = [0u8; 1];
        self.file.read_exact(&mut tag)?;

        let mut len_bytes = [0u8; 4];
        self.file.read_exact(&mut len_bytes)?;
        let payload_len = u32::from_le_bytes(len_bytes) as usize;

        let mut payload = vec![0u8; payload_len];
        self.file.read_exact(&mut payload)?;

        match tag[0] {
            TAG_DIR => {
                let dir: DirMeta = deserialize(&payload)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                Ok(MetaVariant::Dir(dir))
            }
            TAG_FILE => {
                let file_meta: FileMeta = deserialize(&payload)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                Ok(MetaVariant::File(file_meta))
            }
            TAG_FILE_FIXED => {
                let meta = FixedFileMeta::decode(&payload)?;
                Ok(MetaVariant::FixedFile(meta))
            }
            TAG_DIR_FIXED => {
                let meta = FixedDirMeta::decode(&payload)?;
                Ok(MetaVariant::FixedDir(meta))
            }
            TAG_XMETA => {
                let xmeta: XMeta = deserialize(&payload)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                Ok(MetaVariant::XMeta(xmeta))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid tag {} in meta file", tag[0]),
            )),
        }
    }
}

/// Reader for a metadata repository supporting lookup by `MetaEntryLocator`.
///
/// Caches open file handles to avoid repeated `open()` syscalls.
/// Not thread-safe due to interior mutability (`RefCell`).
pub struct MetaRepoReader {
    /// Base directory of the metadata repository.
    base_dir: PathBuf,
    /// Cache of open file handles: file_id → MetaFileReader.
    file_handle_map: std::cell::RefCell<HashMap<u32, MetaFileReader>>,
}

impl MetaRepoReader {
    /// Creates a new repository reader.
    pub fn new<P: AsRef<Path>>(base_dir: P) -> io::Result<Self> {
        let base_dir = base_dir.as_ref().to_path_buf();
        Ok(Self {
            base_dir,
            file_handle_map: std::cell::RefCell::new(HashMap::new()),
        })
    }

    /// Retrieves a metadata entry by its locator.
    pub fn get_meta(&self, meta_loc: MetaEntryLocator) -> io::Result<MetaVariant> {
        let (file_id, offset) = meta_loc;
        let mut cache = self.file_handle_map.borrow_mut();

        let reader = cache.entry(file_id).or_insert_with(|| {
            let path = meta_file_path(&self.base_dir, file_id);
            MetaFileReader::new(path).expect("Failed to open metadata file")
        });

        reader.get_meta(offset)
    }

    /// Retrieves a `FileMeta` by locator.
    ///
    /// # Panics
    /// Panics if the locator does not point to a `FileMeta`.
    pub fn get_fmeta(&self, meta_loc: MetaEntryLocator) -> io::Result<FileMeta> {
        match self.get_meta(meta_loc)? {
            MetaVariant::File(mut f) => {
                if let Some((fid, offset)) = f.xmeta {
                    if let MetaVariant::XMeta(xmeta) = self.get_meta((fid, offset))? {
                        f.apply_xmeta(&xmeta);
                    }
                }
                Ok(f)
            }
            MetaVariant::FixedFile(f) => {
                let mut full = f.into_full();
                if let Some((fid, offset)) = full.xmeta {
                    if let MetaVariant::XMeta(xmeta) = self.get_meta((fid, offset))? {
                        full.apply_xmeta(&xmeta);
                    }
                }
                Ok(full)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Locator does not point to a FileMeta",
            )),
        }
    }

    /// Retrieves a `DirMeta` by locator.
    ///
    /// # Panics
    /// Panics if the locator does not point to a `DirMeta`.
    pub fn get_dmeta(&self, meta_loc: MetaEntryLocator) -> io::Result<DirMeta> {
        match self.get_meta(meta_loc)? {
            MetaVariant::Dir(mut d) => {
                if let Some((fid, offset)) = d.xmeta {
                    if let MetaVariant::XMeta(xmeta) = self.get_meta((fid, offset))? {
                        d.apply_xmeta(&xmeta);
                    }
                }
                Ok(d)
            }
            MetaVariant::FixedDir(f) => {
                let mut full = f.into_full();
                if let Some((fid, offset)) = full.xmeta {
                    if let MetaVariant::XMeta(xmeta) = self.get_meta((fid, offset))? {
                        full.apply_xmeta(&xmeta);
                    }
                }
                Ok(full)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Locator does not point to a DirMeta",
            )),
        }
    }
}
