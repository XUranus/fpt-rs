//! File-set metadata index used by fine-grained restore and copy browsing.
//!
//! The index is derived from the copy's `M_REPO/meta` directory: it never
//! touches the original data source. It is a read-mostly SQLite database so
//! the same format works on Linux, macOS, and Windows.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::control_plan::{join_logical_child, normalize_metadata_path, source_layout_from_spec};
use super::{
    dir_cache_path, file_cache_path, is_regular_mode, DirCacheRandomReader, FileCacheEntry,
    FileCacheRandomReader, FixedSize, MetaRepoReader,
};

pub const FILESET_INDEX_DIR: &str = "index";
const INDEX_SCHEMA: u32 = 2;
const CURRENT_FILE: &str = "current.json";
const TREES_DIR: &str = "trees";
const INSERT_BATCH: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesetIndexEntryKind {
    File,
    Dir,
    Symlink,
    Special,
}

impl FilesetIndexEntryKind {
    fn code(self) -> i64 {
        match self {
            Self::File => 0,
            Self::Dir => 1,
            Self::Symlink => 2,
            Self::Special => 3,
        }
    }

    fn from_code(code: i64) -> io::Result<Self> {
        match code {
            0 => Ok(Self::File),
            1 => Ok(Self::Dir),
            2 => Ok(Self::Symlink),
            3 => Ok(Self::Special),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid file-set index entry kind",
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FilesetIndexStatus {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub index_id: String,
    #[serde(default)]
    pub copy_uuid: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub tree: String,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub created_at_unix: u64,
    #[serde(default)]
    pub dirs: u64,
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub entries: u64,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct FilesetIndexBuildOptions {
    pub meta_dir: PathBuf,
    pub index_dir: PathBuf,
    pub source_spec: String,
    pub copy_uuid: String,
    pub format: String,
}

#[derive(Debug, Clone, Default)]
pub struct FilesetIndexProgress {
    pub dirs: u64,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilesetIndexRecord {
    pub path: String,
    pub kind: FilesetIndexEntryKind,
    pub meta_fid: u32,
    pub meta_offset: u32,
    pub size: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub atime: u64,
    pub mtime: u64,
    pub inode: u64,
    pub devno: u64,
    pub links: u64,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FilesetIndexEntry {
    pub name: String,
    pub path: String,
    pub kind: FilesetIndexEntryKind,
    pub size: u64,
    pub mtime: u64,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FilesetIndexListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<FilesetIndexEntry>,
    pub next_cursor: Option<String>,
}

pub struct FilesetIndexReader {
    conn: Connection,
    status: FilesetIndexStatus,
}

impl FilesetIndexReader {
    pub fn status(&self) -> &FilesetIndexStatus {
        &self.status
    }

    pub fn get(&self, path: &str) -> io::Result<Option<FilesetIndexRecord>> {
        let normalized = crate::path_util::normalize_logical(path);
        let record = self
            .conn
            .query_row(
                "SELECT path,kind,meta_fid,meta_offset,size,mode,uid,gid,atime,mtime,inode,devno,links,has_children
                 FROM entries WHERE path=?1 LIMIT 1",
                params![normalized],
                map_record,
            )
            .optional()
            .map_err(sqlite_io)?;
        record.transpose()
    }

    pub fn list(
        &self,
        path: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> io::Result<FilesetIndexListing> {
        let normalized = crate::path_util::normalize_logical(path);
        let limit = limit.clamp(1, 5000);
        let parent = if normalized == "/" {
            "/".to_string()
        } else {
            normalized.clone()
        };
        let exists: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM entries WHERE path=?1 AND kind=1 LIMIT 1",
                params![normalized],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_io)?;
        if exists.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("directory not found in index: {normalized}"),
            ));
        }
        let cursor_name = cursor
            .map(|value| {
                value
                    .rsplit('/')
                    .find(|part| !part.is_empty())
                    .unwrap_or(value)
            })
            .unwrap_or("");
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path,name,kind,size,mtime,has_children
                 FROM entries
                 WHERE parent=?1 AND name>?2
                 ORDER BY name
                 LIMIT ?3",
            )
            .map_err(sqlite_io)?;
        let rows = stmt
            .query_map(params![parent, cursor_name, (limit + 1) as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .map_err(sqlite_io)?;
        let mut entries = Vec::new();
        let mut next_cursor = None;
        for row in rows {
            let (path, name, kind, size, mtime, has_children) = row.map_err(sqlite_io)?;
            if entries.len() == limit {
                next_cursor = entries
                    .last()
                    .map(|entry: &FilesetIndexEntry| entry.name.clone());
                break;
            }
            entries.push(FilesetIndexEntry {
                name,
                path,
                kind: FilesetIndexEntryKind::from_code(kind)?,
                size: size.max(0) as u64,
                mtime: mtime.max(0) as u64,
                has_children: has_children != 0,
            });
        }
        Ok(FilesetIndexListing {
            path: normalized.clone(),
            parent: if normalized == "/" {
                None
            } else {
                Some(parent_path(&normalized))
            },
            entries,
            next_cursor,
        })
    }

    pub fn visit_subtree(
        &self,
        path: &str,
        visit: &mut dyn FnMut(FilesetIndexRecord) -> io::Result<()>,
    ) -> io::Result<()> {
        let normalized = crate::path_util::normalize_logical(path);
        let prefix = if normalized == "/" {
            "/".to_string()
        } else {
            format!("{normalized}/")
        };
        let upper = prefix_upper(&prefix);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path,kind,meta_fid,meta_offset,size,mode,uid,gid,atime,mtime,inode,devno,links,has_children
                 FROM entries
                 WHERE path>=?1 AND path<?2 AND path<>?3
                 ORDER BY path",
            )
            .map_err(sqlite_io)?;
        let rows = stmt
            .query_map(params![prefix, upper, normalized], map_record)
            .map_err(sqlite_io)?;
        for row in rows {
            let record = row.map_err(sqlite_io)?;
            visit(record?)?;
        }
        Ok(())
    }
}

pub fn load_fileset_index_status(index_dir: &Path) -> io::Result<Option<FilesetIndexStatus>> {
    let path = index_dir.join(CURRENT_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let status: FilesetIndexStatus = serde_json::from_str(&text)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if status.schema != INDEX_SCHEMA {
        return Ok(None);
    }
    Ok(Some(status))
}

pub fn build_fileset_index(
    options: &FilesetIndexBuildOptions,
    progress: &mut dyn FnMut(FilesetIndexProgress),
) -> io::Result<FilesetIndexStatus> {
    let layout = source_layout_from_spec(&options.source_spec);
    let meta_repo = MetaRepoReader::new(&options.meta_dir)?;
    let trees_dir = options.index_dir.join(TREES_DIR);
    std::fs::create_dir_all(&trees_dir)?;
    let index_id = uuid::Uuid::new_v4().to_string();
    let final_tree = trees_dir.join(format!("{index_id}.sqlite"));
    let temp_tree = trees_dir.join(format!(".{index_id}.tmp.sqlite"));
    let _ = std::fs::remove_file(&temp_tree);

    let mut conn = Connection::open(&temp_tree).map_err(sqlite_io)?;
    conn.execute_batch(
        "PRAGMA journal_mode=OFF;
         PRAGMA synchronous=OFF;
         PRAGMA temp_store=MEMORY;
         PRAGMA page_size=8192;
         CREATE TABLE entries (
             parent TEXT NOT NULL,
             name TEXT NOT NULL,
             path TEXT NOT NULL,
             kind INTEGER NOT NULL,
             meta_fid INTEGER NOT NULL,
             meta_offset INTEGER NOT NULL,
             size INTEGER NOT NULL,
             mode INTEGER NOT NULL,
             uid INTEGER NOT NULL,
             gid INTEGER NOT NULL,
             atime INTEGER NOT NULL,
             mtime INTEGER NOT NULL,
             inode INTEGER NOT NULL,
             devno INTEGER NOT NULL,
             links INTEGER NOT NULL,
             has_children INTEGER NOT NULL,
             PRIMARY KEY(parent, name)
         ) WITHOUT ROWID;
         CREATE UNIQUE INDEX entries_path ON entries(path);",
    )
    .map_err(sqlite_io)?;

    let mut dirs = HashSet::new();
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut rows = Vec::with_capacity(INSERT_BATCH);
    let mut snapshot = FilesetIndexProgress::default();

    let result = (|| -> io::Result<()> {
        for entry in std::fs::read_dir(&options.meta_dir)? {
            let path = entry?.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with("dcache_") || name.ends_with(".tmp") {
                continue;
            }
            let fid = name
                .strip_prefix("dcache_")
                .and_then(|s| s.strip_suffix(".dat"))
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid dcache file name")
                })?;
            let dcache_path = dir_cache_path(&options.meta_dir, fid);
            if !dcache_path.exists() {
                continue;
            }
            let mut reader = DirCacheRandomReader::open(&dcache_path)?;
            for idx in 0..reader.total_count() {
                let dcache = reader.read_object(idx)?;
                let dmeta = meta_repo.get_dmeta(dcache.meta_loc)?;
                let logical = normalize_metadata_path(&layout, &dmeta.path);
                rows.push(IndexRow::dir(&logical, &dmeta, &dcache));
                dirs.insert(logical.clone());
                if rows.len() >= INSERT_BATCH {
                    insert_rows(&mut conn, &rows)?;
                    rows.clear();
                    snapshot.dirs = dirs.len() as u64;
                    snapshot.files = files;
                    snapshot.bytes = bytes;
                    progress(snapshot.clone());
                }

                if dcache.files_count > 0 {
                    let fcache_path = file_cache_path(&options.meta_dir, dcache.fcache_fid);
                    let mut freader = FileCacheRandomReader::open(&fcache_path)?;
                    let start = dcache.fcache_offset / FileCacheEntry::SIZE as u32;
                    for i in 0..dcache.files_count {
                        let fentry = freader.read_object(start + i)?;
                        let fmeta = meta_repo.get_fmeta(fentry.meta_loc)?;
                        let logical_file = join_logical_child(&logical, &fmeta.common.name);
                        rows.push(IndexRow::file(&logical, &logical_file, &fmeta, &fentry));
                        files += 1;
                        bytes = bytes.saturating_add(fmeta.size);
                        if rows.len() >= INSERT_BATCH {
                            insert_rows(&mut conn, &rows)?;
                            rows.clear();
                            snapshot.dirs = dirs.len() as u64;
                            snapshot.files = files;
                            snapshot.bytes = bytes;
                            progress(snapshot.clone());
                        }
                    }
                }
            }
        }
        if !rows.is_empty() {
            insert_rows(&mut conn, &rows)?;
        }
        Ok(())
    })();

    if let Err(err) = result {
        drop(conn);
        let _ = std::fs::remove_file(&temp_tree);
        return Err(err);
    }

    conn.execute_batch("PRAGMA optimize;").map_err(sqlite_io)?;
    drop(conn);
    if final_tree.exists() {
        let _ = std::fs::remove_file(&final_tree);
    }
    std::fs::rename(&temp_tree, &final_tree)?;

    let status = FilesetIndexStatus {
        schema: INDEX_SCHEMA,
        state: "ready".to_string(),
        index_id: index_id.clone(),
        copy_uuid: options.copy_uuid.clone(),
        source: options.source_spec.clone(),
        format: options.format.clone(),
        tree: format!("{TREES_DIR}/{index_id}.sqlite"),
        backend: "sqlite".to_string(),
        created_at_unix: now_unix(),
        dirs: dirs.len() as u64,
        files,
        entries: files.saturating_add(dirs.len() as u64),
        bytes,
    };
    write_current(&options.index_dir, &status)?;
    snapshot.dirs = status.dirs;
    snapshot.files = files;
    snapshot.bytes = bytes;
    progress(snapshot);
    Ok(status)
}

pub fn read_fileset_index(index_dir: &Path) -> io::Result<Option<FilesetIndexReader>> {
    let status = match load_fileset_index_status(index_dir)? {
        Some(status) if status.state == "ready" && status.schema == INDEX_SCHEMA => status,
        _ => return Ok(None),
    };
    let tree_path = index_dir.join(&status.tree);
    if !tree_path.is_file() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        &tree_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_io)?;
    let _ = conn.pragma_update(None, "query_only", true);
    let _ = conn.pragma_update(None, "cache_size", -65536_i64);
    let _ = conn.pragma_update(None, "mmap_size", 1_073_741_824_i64);
    Ok(Some(FilesetIndexReader { conn, status }))
}

pub fn list_fileset_index(
    index_dir: &Path,
    path: &str,
    cursor: Option<&str>,
    limit: usize,
) -> io::Result<FilesetIndexListing> {
    let reader = read_fileset_index(index_dir)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "file-set index is not ready"))?;
    reader.list(path, cursor, limit)
}

struct IndexRow {
    parent: String,
    name: String,
    path: String,
    kind: i64,
    meta_fid: i64,
    meta_offset: i64,
    size: i64,
    mode: i64,
    uid: i64,
    gid: i64,
    atime: i64,
    mtime: i64,
    inode: i64,
    devno: i64,
    links: i64,
    has_children: i64,
}

impl IndexRow {
    fn dir(path: &str, meta: &super::DirMeta, dcache: &super::DirCacheEntry) -> Self {
        Self {
            parent: if path == "/" {
                String::new()
            } else {
                parent_path(path)
            },
            name: path_name(path),
            path: path.to_string(),
            kind: FilesetIndexEntryKind::Dir.code(),
            meta_fid: dcache.meta_loc.0 as i64,
            meta_offset: dcache.meta_loc.1 as i64,
            size: 0,
            mode: meta.common.mode as i64,
            uid: meta.common.uid as i64,
            gid: meta.common.gid as i64,
            atime: meta.common.atime as i64,
            mtime: meta.common.mtime as i64,
            inode: meta.common.id as i64,
            devno: meta.common.devno as i64,
            links: 0,
            has_children: 1,
        }
    }

    fn file(dir: &str, path: &str, meta: &super::FileMeta, entry: &FileCacheEntry) -> Self {
        let kind = if meta.common.symlink_target_path.is_some() {
            FilesetIndexEntryKind::Symlink
        } else if is_regular_mode(meta.common.mode) {
            FilesetIndexEntryKind::File
        } else {
            FilesetIndexEntryKind::Special
        };
        Self {
            parent: dir.to_string(),
            name: meta.common.name.clone(),
            path: path.to_string(),
            kind: kind.code(),
            meta_fid: entry.meta_loc.0 as i64,
            meta_offset: entry.meta_loc.1 as i64,
            size: meta.size as i64,
            mode: meta.common.mode as i64,
            uid: meta.common.uid as i64,
            gid: meta.common.gid as i64,
            atime: meta.common.atime as i64,
            mtime: meta.common.mtime as i64,
            inode: meta.common.id as i64,
            devno: meta.common.devno as i64,
            links: meta.links as i64,
            has_children: 0,
        }
    }
}

fn insert_rows(conn: &mut Connection, rows: &[IndexRow]) -> io::Result<()> {
    let tx = conn.transaction().map_err(sqlite_io)?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO entries
                 (parent,name,path,kind,meta_fid,meta_offset,size,mode,uid,gid,atime,mtime,inode,devno,links,has_children)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            )
            .map_err(sqlite_io)?;
        for row in rows {
            stmt.execute(params![
                row.parent,
                row.name,
                row.path,
                row.kind,
                row.meta_fid,
                row.meta_offset,
                row.size,
                row.mode,
                row.uid,
                row.gid,
                row.atime,
                row.mtime,
                row.inode,
                row.devno,
                row.links,
                row.has_children,
            ])
            .map_err(sqlite_io)?;
        }
    }
    tx.commit().map_err(sqlite_io)
}

fn map_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<io::Result<FilesetIndexRecord>> {
    let kind = row.get::<_, i64>(1)?;
    Ok(
        FilesetIndexEntryKind::from_code(kind).map(|kind| FilesetIndexRecord {
            path: row.get(0).unwrap_or_default(),
            kind,
            meta_fid: row.get::<_, i64>(2).unwrap_or(0).max(0) as u32,
            meta_offset: row.get::<_, i64>(3).unwrap_or(0).max(0) as u32,
            size: row.get::<_, i64>(4).unwrap_or(0).max(0) as u64,
            mode: row.get::<_, i64>(5).unwrap_or(0).max(0) as u32,
            uid: row.get::<_, i64>(6).unwrap_or(0).max(0) as u32,
            gid: row.get::<_, i64>(7).unwrap_or(0).max(0) as u32,
            atime: row.get::<_, i64>(8).unwrap_or(0).max(0) as u64,
            mtime: row.get::<_, i64>(9).unwrap_or(0).max(0) as u64,
            inode: row.get::<_, i64>(10).unwrap_or(0).max(0) as u64,
            devno: row.get::<_, i64>(11).unwrap_or(0).max(0) as u64,
            links: row.get::<_, i64>(12).unwrap_or(0).max(0) as u64,
            has_children: row.get::<_, i64>(13).unwrap_or(0) != 0,
        }),
    )
}

fn write_current(index_dir: &Path, status: &FilesetIndexStatus) -> io::Result<()> {
    std::fs::create_dir_all(index_dir)?;
    let path = index_dir.join(CURRENT_FILE);
    let tmp = index_dir.join(format!(".{CURRENT_FILE}.tmp"));
    let text = serde_json::to_string_pretty(status)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn parent_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/".to_string(),
        Some((parent, _)) if parent.is_empty() => "/".to_string(),
        Some((parent, _)) => parent.to_string(),
    }
}

fn path_name(path: &str) -> String {
    if path == "/" {
        "/".to_string()
    } else {
        path.rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(path)
            .to_string()
    }
}

fn prefix_upper(prefix: &str) -> String {
    if prefix == "/" {
        return "0".to_string();
    }
    let mut upper = prefix.trim_end_matches('/').to_string();
    upper.push('0');
    upper
}

fn sqlite_io(err: rusqlite::Error) -> io::Error {
    io::Error::other(format!("file-set index sqlite: {err}"))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::super::control_plan::path_prefix_matches;
    use super::*;

    #[test]
    fn parent_and_name_are_stable() {
        assert_eq!(parent_path("/a/b"), "/a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(path_name("/a/b.txt"), "b.txt");
        assert_eq!(path_name("/a/b/"), "b");
        assert_eq!(path_name("/"), "/");
    }

    #[test]
    fn prefix_bounds_cover_children() {
        assert_eq!(prefix_upper("/"), "0");
        let upper = prefix_upper("/dir1/");
        assert!("/dir1/file.txt".as_bytes() < upper.as_bytes());
        assert!("/dir10/file.txt".as_bytes() > upper.as_bytes());
    }

    #[test]
    fn prefix_matching_is_boundary_aware() {
        assert!(path_prefix_matches("/dir1", "/dir1/file"));
        assert!(!path_prefix_matches("/dir1", "/dir10/file"));
    }
}
