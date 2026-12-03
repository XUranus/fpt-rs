//! # File Metadata Models
//!
//! This module defines shared data structures used to represent file system metadata
//! during both the **scanning** and **backup** phases of the backup system.
//!
//! These models capture essential attributes of files and directories in a
//! cross-platform manner (supporting both Unix-like systems and Windows),
//! including:
//! - Basic metadata (timestamps, permissions, device/inode info)
//! - Security and access control (ACLs, Windows security descriptors)
//! - Special file properties (symlinks, extended attributes, sparseness)
//! - Batched scan results for efficient I/O and serialization
//!
//! All structures are `serde`-serializable to enable persistence to disk
//! (e.g., for checkpointing or incremental backup catalogs) and are designed
//! to be cloned efficiently where needed in multi-threaded pipelines.

use serde;

/// Common metadata shared by both files and directories.
///
/// This structure abstracts platform-specific identifiers and attributes into
/// a unified cross-platform representation:
/// - On **Unix/Linux**: `id` is the inode number, `mode` is the `mode_t` bits,
///   and ACLs/xattrs follow POSIX conventions.
/// - On **Windows**: `id` is the file index (from `FILE_ID_INFO`), `attr` holds
///   `FILE_ATTRIBUTE_*` flags, and security is represented via SDDL strings.
///
/// Timestamps are stored in **seconds since Unix epoch** (UTC) for simplicity
/// and compatibility, though sub-second precision is not preserved.
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct MetaCommon {
    /// Unique identifier: inode (Unix) or file index (Windows).
    pub id: u64,
    /// File type and permission bits (`mode_t` on Unix).
    pub mode: u32,
    /// Owner user ID (0 on platforms without POSIX ownership).
    pub uid: u32,
    /// Owner group ID (0 on platforms without POSIX ownership).
    pub gid: u32,
    /// File attributes (`DWORD` flags like `FILE_ATTRIBUTE_*` on Windows).
    pub attr: u32,
    /// Last access time in seconds since Unix epoch.
    pub atime: u32,
    /// Creation time in seconds since Unix epoch.
    /// Note: On Unix, this typically maps to `stat.st_ctime` (status change time),
    /// not true creation time.
    pub ctime: u32,
    /// Last modification time in seconds since Unix epoch.
    pub mtime: u32,
    /// Device number (major/minor combined); useful for detecting mount boundaries.
    pub devno: u64,

    /// Base name of the file or directory (without parent path).
    pub name: String,
    /// Windows-only: Security descriptor in SDDL string format.
    /// `None` on non-Windows platforms.
    pub security_descriptor: Option<String>,
    /// POSIX access ACL in text form (e.g., from `acl_to_text`).
    /// `None` if not present or on non-POSIX systems.
    pub posix_access_acl: Option<String>,
    /// POSIX default ACL (for directories) in text form.
    /// `None` if not present, not a directory, or on non-POSIX systems.
    pub posix_default_acl: Option<String>,
    /// Target path if this entry is a symbolic link.
    /// `None` for regular files/directories.
    pub symlink_target_path: Option<String>,
    /// Extended attributes (xattrs) serialized as a string (format TBD).
    /// Typically base64-encoded or custom delimited format.
    pub xattributes: Option<String>,
}

/// Metadata specific to a regular file.
///
/// Extends [`MetaCommon`] with file-size, link count, and sparseness information.
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct FileMeta {
    /// Shared common metadata.
    pub common: MetaCommon,
    /// Logical file size in bytes (as reported by `stat.st_size`).
    pub size: u64,
    /// Device ID for special files (character/block devices, FIFOs).
    pub rdev: u64,
    /// Number of hard links to this inode.
    pub links: u64,
    /// List of sparse regions as `(offset, length)` tuples.
    /// Each region represents a hole (unallocated range) in the file.
    /// `None` if sparseness was not checked or the file is not sparse.
    pub sparse_range: Option<Vec<(u64, u64)>>,
    /// Locator of the XMeta record holding variable-length fields.
    #[serde(default)]
    pub xmeta: Option<(u32, u32)>,
}

/// Metadata specific to a directory.
///
/// Extends [`MetaCommon`] with the full path (for context during backup).
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct DirMeta {
    /// Shared common metadata.
    pub common: MetaCommon,
    /// Full absolute path of the directory (used during recovery or validation).
    pub path: String,
    /// Locator of the XMeta record holding variable-length fields.
    #[serde(default)]
    pub xmeta: Option<(u32, u32)>,
}

/// Variable-length metadata separated from the fixed-size FileMeta/DirMeta
/// records on disk.
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct XMeta {
    pub name: String,
    pub path: String,
    pub security_descriptor: Option<String>,
    pub posix_access_acl: Option<String>,
    pub posix_default_acl: Option<String>,
    pub symlink_target_path: Option<String>,
    pub xattributes: Option<String>,
    pub sparse_range: Option<Vec<(u64, u64)>>,
}

impl FileMeta {
    /// Split variable-length fields out into an XMeta record.
    pub fn split_xmeta(&self) -> (FileMeta, XMeta) {
        let xmeta = XMeta {
            name: self.common.name.clone(),
            path: String::new(),
            security_descriptor: self.common.security_descriptor.clone(),
            posix_access_acl: self.common.posix_access_acl.clone(),
            posix_default_acl: self.common.posix_default_acl.clone(),
            symlink_target_path: self.common.symlink_target_path.clone(),
            xattributes: self.common.xattributes.clone(),
            sparse_range: self.sparse_range.clone(),
        };
        let mut fixed = self.clone();
        fixed.common.name.clear();
        fixed.common.security_descriptor = None;
        fixed.common.posix_access_acl = None;
        fixed.common.posix_default_acl = None;
        fixed.common.symlink_target_path = None;
        fixed.common.xattributes = None;
        fixed.sparse_range = None;
        fixed.xmeta = None;
        (fixed, xmeta)
    }

    /// Rehydrate variable-length fields from an XMeta record.
    pub fn apply_xmeta(&mut self, xmeta: &XMeta) {
        self.common.name = xmeta.name.clone();
        self.common.security_descriptor = xmeta.security_descriptor.clone();
        self.common.posix_access_acl = xmeta.posix_access_acl.clone();
        self.common.posix_default_acl = xmeta.posix_default_acl.clone();
        self.common.symlink_target_path = xmeta.symlink_target_path.clone();
        self.common.xattributes = xmeta.xattributes.clone();
        self.sparse_range = xmeta.sparse_range.clone();
        self.xmeta = None;
    }
}

impl DirMeta {
    /// Split variable-length fields out into an XMeta record.
    pub fn split_xmeta(&self) -> (DirMeta, XMeta) {
        let xmeta = XMeta {
            name: self.common.name.clone(),
            path: self.path.clone(),
            security_descriptor: self.common.security_descriptor.clone(),
            posix_access_acl: self.common.posix_access_acl.clone(),
            posix_default_acl: self.common.posix_default_acl.clone(),
            symlink_target_path: self.common.symlink_target_path.clone(),
            xattributes: self.common.xattributes.clone(),
            sparse_range: None,
        };
        let mut fixed = self.clone();
        fixed.common.name.clear();
        fixed.path.clear();
        fixed.common.security_descriptor = None;
        fixed.common.posix_access_acl = None;
        fixed.common.posix_default_acl = None;
        fixed.common.symlink_target_path = None;
        fixed.common.xattributes = None;
        fixed.xmeta = None;
        (fixed, xmeta)
    }

    /// Rehydrate variable-length fields from an XMeta record.
    pub fn apply_xmeta(&mut self, xmeta: &XMeta) {
        self.common.name = xmeta.name.clone();
        self.path = xmeta.path.clone();
        self.common.security_descriptor = xmeta.security_descriptor.clone();
        self.common.posix_access_acl = xmeta.posix_access_acl.clone();
        self.common.posix_default_acl = xmeta.posix_default_acl.clone();
        self.common.symlink_target_path = xmeta.symlink_target_path.clone();
        self.common.xattributes = xmeta.xattributes.clone();
        self.xmeta = None;
    }
}


/// Mask for the POSIX file type bits.
pub const FILE_TYPE_MASK: u32 = 0o170000;
pub const FILE_TYPE_REGULAR: u32 = 0o100000;
pub const FILE_TYPE_FIFO: u32 = 0o010000;
pub const FILE_TYPE_CHAR: u32 = 0o020000;
pub const FILE_TYPE_BLOCK: u32 = 0o060000;
pub const FILE_TYPE_SOCKET: u32 = 0o140000;

/// True when the mode describes a regular file (or a platform without POSIX
/// mode bits, where mode == 0).
pub fn is_regular_mode(mode: u32) -> bool {
    let ft = mode & FILE_TYPE_MASK;
    ft == 0 || ft == FILE_TYPE_REGULAR
}

/// True for FIFO/socket/character/block devices.
pub fn is_special_mode(mode: u32) -> bool {
    matches!(
        mode & FILE_TYPE_MASK,
        FILE_TYPE_FIFO | FILE_TYPE_CHAR | FILE_TYPE_BLOCK | FILE_TYPE_SOCKET
    )
}


/// Serialized fixed-size file metadata record (variable data lives in XMeta).
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct FixedFileMeta {
    pub id: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub attr: u32,
    pub atime: u32,
    pub ctime: u32,
    pub mtime: u32,
    pub devno: u64,
    pub size: u64,
    pub rdev: u64,
    pub links: u64,
    pub xmeta: Option<(u32, u32)>,
}

/// Serialized fixed-size directory metadata record.
#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Default)]
pub struct FixedDirMeta {
    pub id: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub attr: u32,
    pub atime: u32,
    pub ctime: u32,
    pub mtime: u32,
    pub devno: u64,
    pub xmeta: Option<(u32, u32)>,
}

impl FileMeta {
    /// Convert to the fixed serialized record. Variable fields are skipped.
    pub fn to_fixed(&self) -> FixedFileMeta {
        FixedFileMeta {
            id: self.common.id,
            mode: self.common.mode,
            uid: self.common.uid,
            gid: self.common.gid,
            attr: self.common.attr,
            atime: self.common.atime,
            ctime: self.common.ctime,
            mtime: self.common.mtime,
            devno: self.common.devno,
            size: self.size,
            rdev: self.rdev,
            links: self.links,
            xmeta: self.xmeta,
        }
    }
}

impl FixedFileMeta {
    pub fn into_full(self) -> FileMeta {
        FileMeta {
            common: MetaCommon {
                id: self.id,
                mode: self.mode,
                uid: self.uid,
                gid: self.gid,
                attr: self.attr,
                atime: self.atime,
                ctime: self.ctime,
                mtime: self.mtime,
                devno: self.devno,
                ..Default::default()
            },
            size: self.size,
            rdev: self.rdev,
            links: self.links,
            sparse_range: None,
            xmeta: self.xmeta,
        }
    }
}

impl DirMeta {
    pub fn to_fixed(&self) -> FixedDirMeta {
        FixedDirMeta {
            id: self.common.id,
            mode: self.common.mode,
            uid: self.common.uid,
            gid: self.common.gid,
            attr: self.common.attr,
            atime: self.common.atime,
            ctime: self.common.ctime,
            mtime: self.common.mtime,
            devno: self.common.devno,
            xmeta: self.xmeta,
        }
    }
}

impl FixedDirMeta {
    pub fn into_full(self) -> DirMeta {
        DirMeta {
            common: MetaCommon {
                id: self.id,
                mode: self.mode,
                uid: self.uid,
                gid: self.gid,
                attr: self.attr,
                atime: self.atime,
                ctime: self.ctime,
                mtime: self.mtime,
                devno: self.devno,
                ..Default::default()
            },
            path: String::new(),
            xmeta: self.xmeta,
        }
    }
}

pub const FIXED_FILE_SIZE: usize = 76;
pub const FIXED_DIR_SIZE: usize = 52;

fn put_u32(buf: &mut [u8], off: &mut usize, value: u32) {
    buf[*off..*off + 4].copy_from_slice(&value.to_le_bytes());
    *off += 4;
}

fn put_u64(buf: &mut [u8], off: &mut usize, value: u64) {
    buf[*off..*off + 8].copy_from_slice(&value.to_le_bytes());
    *off += 8;
}

fn get_u32(buf: &[u8], off: &mut usize) -> u32 {
    let value = u32::from_le_bytes(buf[*off..*off + 4].try_into().unwrap());
    *off += 4;
    value
}

fn get_u64(buf: &[u8], off: &mut usize) -> u64 {
    let value = u64::from_le_bytes(buf[*off..*off + 8].try_into().unwrap());
    *off += 8;
    value
}

impl FixedFileMeta {
    /// Hand-written fixed-size encoding.
    pub fn encode(&self) -> [u8; FIXED_FILE_SIZE] {
        let mut buf = [0u8; FIXED_FILE_SIZE];
        let mut off = 0;
        put_u64(&mut buf, &mut off, self.id);
        put_u32(&mut buf, &mut off, self.mode);
        put_u32(&mut buf, &mut off, self.uid);
        put_u32(&mut buf, &mut off, self.gid);
        put_u32(&mut buf, &mut off, self.attr);
        put_u32(&mut buf, &mut off, self.atime);
        put_u32(&mut buf, &mut off, self.ctime);
        put_u32(&mut buf, &mut off, self.mtime);
        put_u64(&mut buf, &mut off, self.devno);
        put_u64(&mut buf, &mut off, self.size);
        put_u64(&mut buf, &mut off, self.rdev);
        put_u64(&mut buf, &mut off, self.links);
        let (fid, offset) = self.xmeta.unwrap_or((u32::MAX, 0));
        put_u32(&mut buf, &mut off, fid);
        put_u32(&mut buf, &mut off, offset);
        debug_assert_eq!(off, FIXED_FILE_SIZE);
        buf
    }

    pub fn decode(buf: &[u8]) -> std::io::Result<Self> {
        if buf.len() != FIXED_FILE_SIZE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "fixed FileMeta size mismatch: {} != {}",
                    buf.len(),
                    FIXED_FILE_SIZE
                ),
            ));
        }
        let mut off = 0;
        let mut meta = FixedFileMeta {
            id: get_u64(buf, &mut off),
            mode: get_u32(buf, &mut off),
            uid: get_u32(buf, &mut off),
            gid: get_u32(buf, &mut off),
            attr: get_u32(buf, &mut off),
            atime: get_u32(buf, &mut off),
            ctime: get_u32(buf, &mut off),
            mtime: get_u32(buf, &mut off),
            devno: get_u64(buf, &mut off),
            size: get_u64(buf, &mut off),
            rdev: get_u64(buf, &mut off),
            links: get_u64(buf, &mut off),
            xmeta: None,
        };
        let fid = get_u32(buf, &mut off);
        let offset = get_u32(buf, &mut off);
        if fid != u32::MAX {
            meta.xmeta = Some((fid, offset));
        }
        Ok(meta)
    }
}

impl FixedDirMeta {
    /// Hand-written fixed-size encoding.
    pub fn encode(&self) -> [u8; FIXED_DIR_SIZE] {
        let mut buf = [0u8; FIXED_DIR_SIZE];
        let mut off = 0;
        put_u64(&mut buf, &mut off, self.id);
        put_u32(&mut buf, &mut off, self.mode);
        put_u32(&mut buf, &mut off, self.uid);
        put_u32(&mut buf, &mut off, self.gid);
        put_u32(&mut buf, &mut off, self.attr);
        put_u32(&mut buf, &mut off, self.atime);
        put_u32(&mut buf, &mut off, self.ctime);
        put_u32(&mut buf, &mut off, self.mtime);
        put_u64(&mut buf, &mut off, self.devno);
        let (fid, offset) = self.xmeta.unwrap_or((u32::MAX, 0));
        put_u32(&mut buf, &mut off, fid);
        put_u32(&mut buf, &mut off, offset);
        debug_assert_eq!(off, FIXED_DIR_SIZE);
        buf
    }

    pub fn decode(buf: &[u8]) -> std::io::Result<Self> {
        if buf.len() != FIXED_DIR_SIZE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "fixed DirMeta size mismatch: {} != {}",
                    buf.len(),
                    FIXED_DIR_SIZE
                ),
            ));
        }
        let mut off = 0;
        let mut meta = FixedDirMeta {
            id: get_u64(buf, &mut off),
            mode: get_u32(buf, &mut off),
            uid: get_u32(buf, &mut off),
            gid: get_u32(buf, &mut off),
            attr: get_u32(buf, &mut off),
            atime: get_u32(buf, &mut off),
            ctime: get_u32(buf, &mut off),
            mtime: get_u32(buf, &mut off),
            devno: get_u64(buf, &mut off),
            xmeta: None,
        };
        let fid = get_u32(buf, &mut off);
        let offset = get_u32(buf, &mut off);
        if fid != u32::MAX {
            meta.xmeta = Some((fid, offset));
        }
        Ok(meta)
    }
}

#[cfg(test)]
mod fixed_tests {
    use super::*;

    #[test]
    fn fixed_file_roundtrip() {
        let meta = FixedFileMeta {
            id: 7,
            mode: 0o100644,
            uid: 1,
            gid: 2,
            attr: 3,
            atime: 4,
            ctime: 5,
            mtime: 6,
            devno: 8,
            size: 9,
            rdev: 10,
            links: 11,
            xmeta: Some((12, 13)),
        };
        let decoded = FixedFileMeta::decode(&meta.encode()).unwrap();
        assert_eq!(decoded.id, meta.id);
        assert_eq!(decoded.xmeta, meta.xmeta);
        assert_eq!(decoded.links, meta.links);
    }

    #[test]
    fn fixed_dir_roundtrip() {
        let meta = FixedDirMeta {
            id: 7,
            mode: 0o40755,
            uid: 1,
            gid: 2,
            attr: 3,
            atime: 4,
            ctime: 5,
            mtime: 6,
            devno: 8,
            xmeta: None,
        };
        let decoded = FixedDirMeta::decode(&meta.encode()).unwrap();
        assert_eq!(decoded.id, meta.id);
        assert_eq!(decoded.xmeta, None);
    }
}
