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
    let mut envelope: TaskEnvelope = read_json_file(&args.task_file)?;
    if let TaskRequest::Restore(spec) = &mut envelope.request {
        if spec.failure_log_path.is_none() {
            if let Some(task_dir) = args.status_file.parent() {
                spec.failure_log_path = Some(task_dir.join("failures.json"));
            }
        }
    }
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
        match &envelope.request {
            TaskRequest::Scan(spec) => {
                hook.emit(
                    "scan_task_started",
                    serde_json::json!({ "source": spec.source }),
                );
            }
            TaskRequest::Backup(spec) => {
                let format = match spec.format {
                    crate::agent::BackupFormatArg::Common => "common",
                    crate::agent::BackupFormatArg::Aggregated => "aggregated",
                };
                hook.emit(
                    "job_started",
                    serde_json::json!({
                        "source": spec.source,
                        "target": spec.target,
                        "format": format,
                    }),
                );
            }
            TaskRequest::Restore(spec) => {
                let policy = match spec.policy {
                    crate::agent::RestorePolicyArg::Replace => "replace",
                    crate::agent::RestorePolicyArg::Skip => "skip",
                    crate::agent::RestorePolicyArg::KeepNewer => "newer",
                };
                hook.emit(
                    "restore_started",
                    serde_json::json!({
                        "copy_source": spec.copy_source,
                        "target": spec.target,
                        "policy": policy,
                    }),
                );
            }
            TaskRequest::Mount(spec) => {
                hook.emit(
                    "mount_started",
                    serde_json::json!({
                        "copy_source": spec.copy_source,
                        "mount_point": spec.mount_point,
                        "read_only": true,
                    }),
                );
            }
            TaskRequest::Unmount(spec) => {
                hook.emit(
                    "unmount_started",
                    serde_json::json!({ "mount_point": spec.mount_point }),
                );
            }
            TaskRequest::Index(spec) => {
                hook.emit(
                    "index_task_started",
                    serde_json::json!({
                        "copy_source": spec.copy_source,
                        "copy_name": spec.copy_name,
                    }),
                );
            }
        }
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
                if matches!(envelope.request, TaskRequest::Scan(_)) {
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
                hook.emit_level(
                    "job_failed",
                    -1,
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
