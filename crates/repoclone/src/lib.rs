//! Temporary Linux clone helper for permanent incremental snapshots.
//!
//! The tool prefers copy-on-write reflinks (`FICLONE`) when the underlying
//! filesystem supports them, and falls back to a regular copy. Hardlink mode
//! is provided for tests and for filesystems where a cheap baseline is enough
//! (the caller must break links before modifying the clone).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneMode {
    /// Try copy-on-write reflink first, then fall back to a byte copy.
    Reflink,
    /// Always perform a byte copy.
    Copy,
    /// Create hardlinks to the source files.
    Hardlink,
}

impl CloneMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "reflink" => Some(Self::Reflink),
            "copy" => Some(Self::Copy),
            "hardlink" => Some(Self::Hardlink),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct CloneStats {
    pub dirs: u64,
    pub files: u64,
    pub symlinks: u64,
    pub bytes: u64,
    pub reflinked: u64,
}

/// Recursively clone `src` into `dst`.
pub fn clone_tree(src: &Path, dst: &Path, mode: CloneMode) -> io::Result<CloneStats> {
    if !src.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("source is not a directory: {}", src.display()),
        ));
    }
    let mut stats = CloneStats::default();
    clone_dir(src, dst, mode, &mut stats)?;
    Ok(stats)
}

fn clone_dir(src: &Path, dst: &Path, mode: CloneMode, stats: &mut CloneStats) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());

        if file_type.is_dir() {
            stats.dirs += 1;
            clone_dir(&src_path, &dst_path, mode, stats)?;
        } else if file_type.is_symlink() {
            clone_symlink(&src_path, &dst_path)?;
            stats.symlinks += 1;
        } else {
            let bytes = clone_file(&src_path, &dst_path, mode, stats)?;
            stats.files += 1;
            stats.bytes += bytes;
        }
    }

    #[cfg(unix)]
    copy_metadata_and_times(src, dst)?;

    Ok(())
}

#[cfg(unix)]
fn clone_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;

    if dst.exists() || fs::symlink_metadata(dst).is_ok() {
        let _ = fs::remove_file(dst);
    }
    let target = fs::read_link(src)?;
    symlink(target, dst)
}

#[cfg(not(unix))]
fn clone_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    fs::copy(src, dst).map(|_| ())
}

fn clone_file(src: &Path, dst: &Path, mode: CloneMode, stats: &mut CloneStats) -> io::Result<u64> {
    let metadata = fs::metadata(src)?;
    let logical_size = metadata.len();

    match mode {
        CloneMode::Hardlink => {
            if dst.exists() {
                let _ = fs::remove_file(dst);
            }
            fs::hard_link(src, dst)?;
        }
        CloneMode::Reflink => {
            if try_reflink(src, dst)? {
                stats.reflinked += 1;
            } else {
                fs::copy(src, dst)?;
            }
        }
        CloneMode::Copy => {
            fs::copy(src, dst)?;
        }
    }

    #[cfg(unix)]
    copy_metadata_and_times(src, dst)?;

    Ok(logical_size)
}

#[cfg(target_os = "linux")]
fn try_reflink(src: &Path, dst: &Path) -> io::Result<bool> {
    use std::os::unix::io::AsRawFd;

    // FICLONE = _IOW(0x94, 9, int)
    const FICLONE: libc::c_ulong = 0x4004_9409;

    let src_file = File::open(src)?;
    let dst_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(dst)?;
    let rc = unsafe {
        libc::ioctl(
            dst_file.as_raw_fd(),
            FICLONE,
            src_file.as_raw_fd() as libc::c_int,
        )
    };
    if rc == 0 {
        Ok(true)
    } else {
        // Remove the truncated destination before falling back to copy.
        let _ = fs::remove_file(dst);
        Ok(false)
    }
}

#[cfg(not(target_os = "linux"))]
fn try_reflink(_src: &Path, _dst: &Path) -> io::Result<bool> {
    Ok(false)
}

#[cfg(unix)]
fn copy_metadata_and_times(src: &Path, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::symlink_metadata(src)?;
    if !metadata.file_type().is_symlink() {
        let perms = fs::Permissions::from_mode(metadata.permissions().mode());
        fs::set_permissions(dst, perms)?;
    }

    let atime = metadata
        .accessed()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let times = [
        libc::timespec {
            tv_sec: atime,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: mtime,
            tv_nsec: 0,
        },
    ];
    let Ok(path) = CString::new(dst.as_os_str().as_encoded_bytes()) else {
        return Ok(());
    };
    let flags = if metadata.file_type().is_symlink() {
        libc::AT_SYMLINK_NOFOLLOW
    } else {
        0
    };
    unsafe {
        libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), flags);
    }
    Ok(())
}

#[cfg(not(unix))]
fn copy_metadata_and_times(_src: &Path, _dst: &Path) -> io::Result<()> {
    Ok(())
}
