//! On-disk format headers for metadata and cache files.
//!
//! New files start with a 16-byte header:
//! `[magic: 8][version: u32 LE][header_size: u32 LE]`.
//! Legacy files without the magic are still readable; their data starts at 0.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

pub const META_MAGIC: [u8; 8] = *b"FPTMETA\0";
pub const CACHE_MAGIC: [u8; 8] = *b"FPTCACH\0";
pub const FORMAT_VERSION: u32 = 2;
pub const HEADER_SIZE: u32 = 16;

#[derive(Debug, Clone, Copy)]
pub struct HeaderInfo {
    #[allow(dead_code)]
    pub version: u32,
    pub data_offset: u32,
}

/// Write a format header to a newly created (empty) file.
pub fn write_header(file: &mut File, magic: &[u8; 8]) -> io::Result<()> {
    let mut header = [0u8; HEADER_SIZE as usize];
    header[..8].copy_from_slice(magic);
    header[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&HEADER_SIZE.to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header)?;
    file.seek(SeekFrom::End(0))?;
    Ok(())
}

/// Inspect a file's header. Returns `None` for legacy files without a header.
pub fn read_header(file: &mut File, magic: &[u8; 8]) -> io::Result<Option<HeaderInfo>> {
    let len = file.metadata()?.len();
    if len == 0 {
        return Ok(None);
    }
    let mut header = [0u8; HEADER_SIZE as usize];
    file.seek(SeekFrom::Start(0))?;
    let n = file.read(&mut header)?;
    if n < HEADER_SIZE as usize || &header[..8] != magic {
        return Ok(None);
    }
    let version = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let header_size = u32::from_le_bytes(header[12..16].try_into().unwrap());
    if version != FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported file format version {version} (supported: {FORMAT_VERSION})"),
        ));
    }
    if header_size < HEADER_SIZE || header_size as u64 > len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid header size {header_size} for file of {len} bytes"),
        ));
    }
    Ok(Some(HeaderInfo {
        version,
        data_offset: header_size,
    }))
}

/// Ensure an existing/new file has a header and return the data offset.
pub fn ensure_header(file: &mut File, magic: &[u8; 8]) -> io::Result<u32> {
    let len = file.metadata()?.len();
    if len == 0 {
        write_header(file, magic)?;
        return Ok(HEADER_SIZE);
    }
    match read_header(file, magic)? {
        Some(info) => Ok(info.data_offset),
        None => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn writes_and_reads_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.dat");
        let mut file = File::create(&path).unwrap();
        write_header(&mut file, &META_MAGIC).unwrap();
        file.write_all(b"payload").unwrap();
        let mut file = File::open(&path).unwrap();
        let info = read_header(&mut file, &META_MAGIC).unwrap().unwrap();
        assert_eq!(info.version, FORMAT_VERSION);
        assert_eq!(info.data_offset, HEADER_SIZE);
    }

    #[test]
    fn legacy_files_have_no_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.dat");
        std::fs::write(&path, b"raw data").unwrap();
        let mut file = File::open(&path).unwrap();
        assert!(read_header(&mut file, &CACHE_MAGIC).unwrap().is_none());
    }
}
