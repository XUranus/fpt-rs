//! Single-task worker entry point for the ProtectAgent binary.

use chrono::Utc;

use crate::agent::events::EventReporter;
use crate::agent::io::{read_json_file, write_status_file};
use crate::agent::runtime::run_request;
use crate::agent::spec::{TaskEnvelope, TaskRequest, TaskState, TaskStats, TaskStatusSnapshot};
use crate::cancel::CancelToken;

#[derive(clap::Parser, Debug)]
pub struct WorkerArgs {
    #[arg(long)]
    pub task_file: std::path::PathBuf,

    #[arg(long)]
    pub status_file: std::path::PathBuf,
}

pub fn run_worker(args: WorkerArgs) -> Result<(), Box<dyn std::error::Error>> {
    let envelope: TaskEnvelope = read_json_file(&args.task_file)?;
    let pid = std::process::id();
    let created_at = Utc::now().to_rfc3339();

    let mut snapshot = TaskStatusSnapshot {
        uuid: envelope.uuid.clone(),
        kind: envelope.request.kind(),
        state: TaskState::Starting,
        pid: Some(pid),
        created_at: created_at.clone(),
        started_at: Some(created_at),
        finished_at: None,
        message: Some("worker starting".to_string()),
        exit_code: None,
        stats: TaskStats::None,
        request: envelope.request.clone(),
    };
    write_status_file(&args.status_file, &snapshot)?;

    crate::logging::init(envelope.request.verbose());
    let cancel = CancelToken::new();
    crate::cancel::install_global(cancel.clone());
    #[cfg(unix)]
    {
        use signal_hook::consts::signal::{SIGINT, SIGTERM};
        let _ = signal_hook::flag::register(SIGTERM, cancel.flag());
        let _ = signal_hook::flag::register(SIGINT, cancel.flag());
    }
    if let Some(task_dir) = args.status_file.parent() {
        spawn_cancel_file_watcher(task_dir.to_path_buf(), cancel.clone());
    }

    snapshot.state = TaskState::Running;
    snapshot.message = Some("task running".to_string());
    write_status_file(&args.status_file, &snapshot)?;

    let reporter = envelope
        .request
        .event_callback()
        .cloned()
        .map(|callback| EventReporter::start(callback, envelope.uuid.clone()));
    let hook = reporter.as_ref().map(EventReporter::hook);
    if let Some(hook) = &hook {
        let (source, target, format) = match &envelope.request {
            TaskRequest::Scan(spec) => (spec.source.as_str(), "", "scan"),
            TaskRequest::Backup(spec) => (
                spec.source.as_str(),
                spec.target.as_str(),
                match spec.format {
                    crate::agent::BackupFormatArg::Common => "common",
                    crate::agent::BackupFormatArg::Aggregated => "aggregated",
                },
            ),
            TaskRequest::Restore(spec) => {
                (spec.copy_source.as_str(), spec.target.as_str(), "restore")
            }
        };
        hook.emit(
            "job_started",
            serde_json::json!({
                "source": source,
                "target": target,
                "format": format,
            }),
        );
    }

    let result = run_request(&envelope.request, &cancel, hook.as_ref());

    if cancel.is_cancelled() {
        snapshot.state = TaskState::Stopped;
        snapshot.finished_at = Some(Utc::now().to_rfc3339());
        snapshot.message = Some("task cancelled".to_string());
        snapshot.exit_code = Some(1);
        if let Ok(stats) = result {
            snapshot.stats = stats;
        }
        if let Some(hook) = &hook {
            hook.emit(
                "job_stopped",
                serde_json::json!({ "message": "task cancelled" }),
            );
        }
        write_status_file(&args.status_file, &snapshot)?;
        drop(hook);
        if let Some(reporter) = reporter {
            reporter.finish();
        }
        return Ok(());
    }

    match result {
        Ok(stats) => {
            snapshot.state = TaskState::Completed;
            snapshot.finished_at = Some(Utc::now().to_rfc3339());
            snapshot.message = Some("task completed".to_string());
            snapshot.stats = stats;
            snapshot.exit_code = Some(0);
            if let Some(hook) = &hook {
                if !matches!(envelope.request, TaskRequest::Backup(_)) {
                    hook.emit("job_completed", serde_json::json!({}));
                }
            }
            write_status_file(&args.status_file, &snapshot)?;
            drop(hook);
            if let Some(reporter) = reporter {
                reporter.finish();
            }
            Ok(())
        }
        Err(err) => {
            snapshot.state = TaskState::Failed;
            snapshot.finished_at = Some(Utc::now().to_rfc3339());
            snapshot.message = Some(err.to_string());
            snapshot.exit_code = Some(1);
            if let Some(hook) = &hook {
                hook.emit(
                    "job_failed",
                    serde_json::json!({ "message": err.to_string() }),
                );
            }
            write_status_file(&args.status_file, &snapshot)?;
            drop(hook);
            if let Some(reporter) = reporter {
                reporter.finish();
            }
            Err(err)
        }
    }
}

/// Cross-platform fallback cancellation: the scheduler writes a `CANCEL`
/// marker in the task directory. This works on Windows where POSIX signals are
/// not available and complements SIGTERM on Unix.
pub(crate) fn spawn_cancel_file_watcher(
    task_dir: std::path::PathBuf,
    cancel: CancelToken,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("fpt-agent-cancel-watch".to_string())
        .spawn(move || {
            let marker = task_dir.join("CANCEL");
            while !cancel.is_cancelled() {
                if marker.exists() {
                    cancel.cancel();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        })
        .expect("failed to spawn cancel watcher")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_marker_sets_token() {
        let tmp = tempfile::tempdir().unwrap();
        let token = CancelToken::new();
        let _watch = spawn_cancel_file_watcher(tmp.path().to_path_buf(), token.clone());
        std::fs::write(tmp.path().join("CANCEL"), b"1").unwrap();
        for _ in 0..50 {
            if token.is_cancelled() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(token.is_cancelled());
    }
}
