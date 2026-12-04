//! Single-task worker entry point for the ProtectAgent binary.

use chrono::Utc;

use crate::agent::io::{read_json_file, write_status_file};
use crate::cancel::CancelToken;
use crate::agent::runtime::run_request;
use crate::agent::spec::{TaskEnvelope, TaskState, TaskStats, TaskStatusSnapshot};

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

    let result = run_request(&envelope.request, &cancel);

    if cancel.is_cancelled() {
        snapshot.state = TaskState::Stopped;
        snapshot.finished_at = Some(Utc::now().to_rfc3339());
        snapshot.message = Some("task cancelled".to_string());
        snapshot.exit_code = Some(1);
        if let Ok(stats) = result {
            snapshot.stats = stats;
        }
        write_status_file(&args.status_file, &snapshot)?;
        return Ok(());
    }

    match result {
        Ok(stats) => {
            snapshot.state = TaskState::Completed;
            snapshot.finished_at = Some(Utc::now().to_rfc3339());
            snapshot.message = Some("task completed".to_string());
            snapshot.stats = stats;
            snapshot.exit_code = Some(0);
            write_status_file(&args.status_file, &snapshot)?;
            Ok(())
        }
        Err(err) => {
            snapshot.state = TaskState::Failed;
            snapshot.finished_at = Some(Utc::now().to_rfc3339());
            snapshot.message = Some(err.to_string());
            snapshot.exit_code = Some(1);
            write_status_file(&args.status_file, &snapshot)?;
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
