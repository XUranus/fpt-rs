use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde::Serialize;

pub use crate::retry::{retry_async, retry_async_item, retry_sync, retry_sync_item, RetryPolicy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureLogFormat {
    Csv,
    Json,
    Xml,
}

impl FailureLogFormat {
    pub fn extension(self) -> &'static str {
        match self {
            FailureLogFormat::Csv => "csv",
            FailureLogFormat::Json => "json",
            FailureLogFormat::Xml => "xml",
        }
    }
}

impl fmt::Display for FailureLogFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FailureLogFormat::Csv => write!(f, "csv"),
            FailureLogFormat::Json => write!(f, "json"),
            FailureLogFormat::Xml => write!(f, "xml"),
        }
    }
}

#[derive(Debug, Clone)]
/// Configuration for writing structured failure logs.
pub struct FailureLogConfig {
    /// Path to the failure log file.
    pub path: PathBuf,
    /// Output format (JSON lines or CSV).
    pub format: FailureLogFormat,
}

impl FailureLogConfig {
    /// Create a new failure log configuration.
    pub fn new(path: impl Into<PathBuf>, format: FailureLogFormat) -> Self {
        Self {
            path: path.into(),
            format,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureItemType {
    File,
    Directory,
    Symlink,
    Special,
    Block,
    Unknown,
}

impl FailureItemType {
    fn as_str(self) -> &'static str {
        match self {
            FailureItemType::File => "file",
            FailureItemType::Directory => "directory",
            FailureItemType::Symlink => "symlink",
            FailureItemType::Special => "special",
            FailureItemType::Block => "block",
            FailureItemType::Unknown => "unknown",
        }
    }
}

/// A single failure record capturing what went wrong during a backup/scan operation.
#[derive(Debug, Clone, Serialize)]
pub struct FailureRecord {
    pub time: String,
    pub phase: String,
    pub operation: String,
    pub item_type: FailureItemType,
    pub path: String,
    pub code: String,
    pub detail: String,
    pub attempts: u32,
}

impl FailureRecord {
    /// Create a failure record with explicit fields.
    pub fn new(
        phase: impl Into<String>,
        operation: impl Into<String>,
        item_type: FailureItemType,
        path: impl Into<String>,
        code: impl Into<String>,
        detail: impl Into<String>,
        attempts: u32,
    ) -> Self {
        Self {
            time: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            phase: phase.into(),
            operation: operation.into(),
            item_type,
            path: path.into(),
            code: code.into(),
            detail: detail.into(),
            attempts,
        }
    }

    pub fn from_io_error(
        phase: impl Into<String>,
        operation: impl Into<String>,
        item_type: FailureItemType,
        path: impl Into<String>,
        err: &io::Error,
        attempts: u32,
    ) -> Self {
        let code = classify_io_error(err);
        Self::new(
            phase,
            operation,
            item_type,
            path,
            code,
            err.to_string(),
            attempts,
        )
    }

    pub fn from_detail(
        phase: impl Into<String>,
        operation: impl Into<String>,
        item_type: FailureItemType,
        path: impl Into<String>,
        detail: impl Into<String>,
        attempts: u32,
    ) -> Self {
        let detail = detail.into();
        let code = classify_error_detail(&detail);
        Self::new(phase, operation, item_type, path, code, detail, attempts)
    }
}

/// Thread-safe writer for structured failure records.
///
/// Wraps a file handle behind a `Mutex`. Each call to [`record`](Self::record)
/// appends one entry (JSON line or CSV row) to the failure log.
#[derive(Clone)]
pub struct FailureRecorder {
    inner: Arc<Mutex<FailureRecorderInner>>,
}

impl fmt::Debug for FailureRecorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FailureRecorder")
    }
}

struct FailureRecorderInner {
    format: FailureLogFormat,
    file: File,
    wrote_any: bool,
}

impl FailureRecorder {
    /// Open a failure log file and write the header (for CSV) or prepare for JSON lines.
    pub fn create(config: &FailureLogConfig) -> io::Result<Self> {
        if let Some(parent) = config.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = File::create(&config.path)?;
        match config.format {
            FailureLogFormat::Csv => {
                writeln!(
                    file,
                    "time,phase,operation,item_type,path,code,detail,attempts"
                )?;
            }
            FailureLogFormat::Json => {
                writeln!(file, "[")?;
            }
            FailureLogFormat::Xml => {
                writeln!(file, "<failures>")?;
            }
        }
        Ok(Self {
            inner: Arc::new(Mutex::new(FailureRecorderInner {
                format: config.format,
                file,
                wrote_any: false,
            })),
        })
    }

    pub fn record(&self, record: FailureRecord) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Err(e) = inner.write_record(&record) {
                log::warn!("Failed to write failure record: {e}");
            }
        }
    }
}

impl FailureRecorderInner {
    fn write_record(&mut self, record: &FailureRecord) -> io::Result<()> {
        match self.format {
            FailureLogFormat::Csv => {
                let mut writer = csv::WriterBuilder::new()
                    .has_headers(false)
                    .from_writer(Vec::new());
                writer.serialize(record)?;
                let data = writer.into_inner().map_err(csv_into_inner_err)?;
                self.file.write_all(&data)?;
            }
            FailureLogFormat::Json => {
                if self.wrote_any {
                    writeln!(self.file, ",")?;
                }
                serde_json::to_writer_pretty(&mut self.file, record)?;
            }
            FailureLogFormat::Xml => {
                write!(
                    self.file,
                    "  <failure><time>{}</time><phase>{}</phase><operation>{}</operation><item_type>{}</item_type><path>{}</path><code>{}</code><detail>{}</detail><attempts>{}</attempts></failure>\n",
                    xml_escape(&record.time),
                    xml_escape(&record.phase),
                    xml_escape(&record.operation),
                    record.item_type.as_str(),
                    xml_escape(&record.path),
                    xml_escape(&record.code),
                    xml_escape(&record.detail),
                    record.attempts,
                )?;
            }
        }
        self.wrote_any = true;
        self.file.flush()
    }
}

impl Drop for FailureRecorderInner {
    fn drop(&mut self) {
        let _ = match self.format {
            FailureLogFormat::Csv => Ok(()),
            FailureLogFormat::Json => writeln!(self.file, "\n]"),
            FailureLogFormat::Xml => writeln!(self.file, "</failures>"),
        };
        let _ = self.file.flush();
    }
}

fn csv_into_inner_err(err: csv::IntoInnerError<csv::Writer<Vec<u8>>>) -> io::Error {
    io::Error::new(io::ErrorKind::Other, err.to_string())
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn classify_io_error(err: &io::Error) -> String {
    if let Some(code) = err.raw_os_error() {
        classify_errno(code)
    } else {
        classify_error_detail(&err.to_string())
    }
}

pub fn classify_errno(code: i32) -> String {
    match code {
        libc::EPERM => "EPERM",
        libc::EACCES => "EACCES",
        libc::ENOENT => "ENOENT",
        libc::ENOSPC => "ENOSPC",
        libc::EEXIST => "EEXIST",
        libc::EIO => "EIO",
        libc::ENOTDIR => "ENOTDIR",
        libc::EISDIR => "EISDIR",
        libc::EBUSY => "EBUSY",
        libc::EROFS => "EROFS",
        libc::ETIMEDOUT => "ETIMEDOUT",
        libc::ECONNRESET => "ECONNRESET",
        libc::ECONNREFUSED => "ECONNREFUSED",
        _ => return format!("ERRNO_{code}"),
    }
    .to_string()
}

pub fn classify_error_detail(detail: &str) -> String {
    let upper = detail.to_ascii_uppercase();
    for token in [
        "EPERM",
        "EACCES",
        "ENOENT",
        "ENOSPC",
        "EEXIST",
        "EIO",
        "ENOTDIR",
        "EISDIR",
        "EBUSY",
        "EROFS",
        "ETIMEDOUT",
        "ECONNRESET",
        "ECONNREFUSED",
    ] {
        if upper.contains(token) {
            return token.to_string();
        }
    }
    for token in [
        "NFS3ERR_JUKEBOX",
        "NFS3ERR_ACCES",
        "NFS3ERR_NOENT",
        "NFS3ERR_NOSPC",
        "NFS3ERR_IO",
        "OBJECT PATH NOT FOUND",
        "NETWORK NAME DELETED",
        "ACCESS DENIED",
        "PERMISSION DENIED",
        "NO SUCH FILE",
        "NO SPACE LEFT",
    ] {
        if upper.contains(token) {
            return token.replace(' ', "_");
        }
    }
    "UNKNOWN".to_string()
}

pub fn failure_file_path(dir: &Path, base_name: &str, format: FailureLogFormat) -> PathBuf {
    dir.join(format!("{base_name}.{}", format.extension()))
}
