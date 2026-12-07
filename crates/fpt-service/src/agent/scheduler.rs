//! In-process ProtectAgent task scheduler.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use chrono::Utc;

use crate::agent::io::{read_json_file, write_json_file, write_status_file};
use crate::agent::runtime::run_request;
use crate::agent::spec::{
    TaskEnvelope, TaskKind, TaskRequest, TaskState, TaskStats, TaskStatusSnapshot,
};
use crate::cancel::CancelToken;

#[derive(Debug, Clone, serde::Serialize)]
pub struct FailureFile {
    pub name: String,
    pub content: String,
}

fn collect_failure_files(dir: &std::path::Path, out: &mut Vec<FailureFile>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let upper = name.to_ascii_uppercase();
        if !upper.contains("FAILURE") {
            continue;
        }
        if let Ok(content) = fs::read_to_string(&path) {
            out.push(FailureFile {
                name: name.to_string(),
                content,
            });
        }
    }
}

struct State {
    pending: VecDeque<TaskEnvelope>,
    tasks: HashMap<String, TaskStatusSnapshot>,
    running_scanners: usize,
    running_transfers: usize,
    cancelled: HashSet<String>,
    tokens: HashMap<String, CancelToken>,
}

#[derive(Clone)]
enum ExecutionMode {
    InProcess,
    Subprocess(PathBuf),
}

/// Bounded in-process scheduler.
///
/// Scanner tasks and backup/restore tasks have separate concurrency limits.
/// The dispatcher only starts work when a slot is available.
///
/// The daemon uses [`Scheduler::new_subprocess`]: each task runs in a dedicated
/// worker process for cancellation and per-task log isolation. The in-process
/// mode is retained for tests and embedding.
pub struct Scheduler {
    state: Arc<(Mutex<State>, Condvar)>,
    runtime_dir: PathBuf,
    max_scanners: usize,
    max_transfers: usize,
    mode: ExecutionMode,
    children: Arc<Mutex<HashMap<String, Child>>>,
}

impl Scheduler {
    pub fn new(
        runtime_dir: impl Into<PathBuf>,
        max_scanners: usize,
        max_transfers: usize,
    ) -> Result<Self, std::io::Error> {
        let runtime_dir = runtime_dir.into();
        fs::create_dir_all(&runtime_dir)?;
        let mut state = State {
            pending: VecDeque::new(),
            tasks: HashMap::new(),
            running_scanners: 0,
            running_transfers: 0,
            cancelled: HashSet::new(),
            tokens: HashMap::new(),
        };
        recover_tasks(&runtime_dir, &mut state);
        Ok(Self {
            state: Arc::new((Mutex::new(state), Condvar::new())),
            runtime_dir,
            max_scanners: max_scanners.max(1),
            max_transfers: max_transfers.max(1),
            mode: ExecutionMode::InProcess,
            children: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Scheduler that executes each task in an `fpt-agent worker` subprocess.
    ///
    /// This gives real running-task cancellation (signal) and isolates stdout /
    /// stderr per task UUID.
    pub fn new_subprocess(
        runtime_dir: impl Into<PathBuf>,
        max_scanners: usize,
        max_transfers: usize,
        worker_exe: impl Into<PathBuf>,
    ) -> Result<Self, std::io::Error> {
        let mut scheduler = Self::new(runtime_dir, max_scanners, max_transfers)?;
        scheduler.mode = ExecutionMode::Subprocess(worker_exe.into());
        Ok(scheduler)
    }

    pub fn start(self: &Arc<Self>) {
        let scheduler = Arc::clone(self);
        thread::Builder::new()
            .name("fpt-agent-scheduler".to_string())
            .spawn(move || scheduler.dispatch_loop())
            .expect("failed to start scheduler thread");
    }

    pub fn submit(&self, envelope: TaskEnvelope) -> Result<TaskStatusSnapshot, String> {
        let task_dir = self.runtime_dir.join(&envelope.uuid);
        fs::create_dir_all(&task_dir).map_err(|e| e.to_string())?;
        let mut persisted = envelope.clone();
        persisted.request.clear_sudo_password();
        write_json_file(&task_dir.join("request.json"), &persisted).map_err(|e| e.to_string())?;
        let now = Utc::now().to_rfc3339();
        let snapshot = TaskStatusSnapshot {
            uuid: envelope.uuid.clone(),
            kind: envelope.request.kind(),
            state: TaskState::Created,
            pid: None,
            created_at: now.clone(),
            started_at: None,
            finished_at: None,
            message: Some("queued".to_string()),
            exit_code: None,
            stats: TaskStats::None,
            request: persisted.request.clone(),
        };
        write_status_file(&task_dir.join("status.json"), &snapshot).map_err(|e| e.to_string())?;

        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        if state.tasks.contains_key(&envelope.uuid) {
            return Err(format!("task already exists: {}", envelope.uuid));
        }
        state
            .tokens
            .insert(envelope.uuid.clone(), CancelToken::new());
        state.tasks.insert(envelope.uuid.clone(), snapshot.clone());
        state.pending.push_back(envelope);
        cv.notify_all();
        Ok(snapshot)
    }

    pub fn get(&self, uuid: &str) -> Option<TaskStatusSnapshot> {
        let (lock, _) = &*self.state;
        let state = lock.lock().unwrap_or_else(|p| p.into_inner());
        state.tasks.get(uuid).cloned()
    }

    pub fn list(&self) -> Vec<TaskStatusSnapshot> {
        let (lock, _) = &*self.state;
        let state = lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut tasks: Vec<_> = state.tasks.values().cloned().collect();
        tasks.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        tasks
    }

    pub fn failure_files(&self, uuid: &str) -> Result<Vec<FailureFile>, String> {
        let task_dir = self.task_dir(uuid);
        let envelope: TaskEnvelope =
            read_json_file(&task_dir.join("request.json")).map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        let task_failures = task_dir.join("failures.json");
        if let Ok(content) = fs::read_to_string(&task_failures) {
            files.push(FailureFile {
                name: "failures.json".to_string(),
                content,
            });
        }
        match &envelope.request {
            TaskRequest::Backup(spec) => {
                if let Some(copy_name) = &spec.copy_name {
                    let logs = PathBuf::from(&spec.target)
                        .join(copy_name)
                        .join("C_REPO")
                        .join("logs");
                    collect_failure_files(&logs, &mut files);
                }
            }
            TaskRequest::Scan(spec) => {
                collect_failure_files(&spec.ctrl_dir, &mut files);
            }
            TaskRequest::Mount(_) | TaskRequest::Unmount(_) | TaskRequest::Index(_) => {}
            TaskRequest::Restore(spec) => {
                if let Some(path) = &spec.failure_log_path {
                    if path != &task_failures {
                        if let Ok(content) = fs::read_to_string(path) {
                            files.push(FailureFile {
                                name: path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| "failures.json".to_string()),
                                content,
                            });
                        }
                    }
                }
            }
        }
        let mut merged = Vec::new();
        let mut remaining = Vec::new();
        for file in files {
            if let Ok(mut records) = serde_json::from_str::<Vec<serde_json::Value>>(&file.content) {
                merged.append(&mut records);
            } else {
                remaining.push(file);
            }
        }
        if !merged.is_empty() {
            remaining.insert(
                0,
                FailureFile {
                    name: "failures.json".to_string(),
                    content: serde_json::to_string_pretty(&merged).unwrap_or_else(|_| "[]".into()),
                },
            );
        }
        Ok(remaining)
    }

    pub fn logs(&self, uuid: &str) -> Result<String, String> {
        let path = self.task_dir(uuid).join("agent.log");
        match fs::read_to_string(path) {
            Ok(value) => Ok(value),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Cancel a task that has not started yet. Running tasks cannot be
    /// interrupted because the backup/restore engines do not expose
    /// cancellation hooks yet.
    pub fn cancel(&self, uuid: &str) -> Result<TaskStatusSnapshot, String> {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        let state_name = state
            .tasks
            .get(uuid)
            .map(|snapshot| snapshot.state)
            .ok_or_else(|| format!("task not found: {uuid}"))?;
        match state_name {
            TaskState::Created => {
                state.pending.retain(|item| item.uuid != uuid);
                let snapshot = state.tasks.get_mut(uuid).expect("task must exist");
                snapshot.state = TaskState::Stopped;
                snapshot.finished_at = Some(Utc::now().to_rfc3339());
                snapshot.message = Some("cancelled before start".to_string());
                snapshot.exit_code = Some(1);
                let result = snapshot.clone();
                drop(state);
                self.persist(&result);
                cv.notify_all();
                Ok(result)
            }
            TaskState::Starting | TaskState::Running | TaskState::Stopping => {
                state.cancelled.insert(uuid.to_string());
                if let Some(token) = state.tokens.get(uuid) {
                    token.cancel();
                }
                let snapshot = state.tasks.get_mut(uuid).expect("task must exist");
                snapshot.state = TaskState::Stopping;
                snapshot.message = Some("cancellation requested".to_string());
                let result = snapshot.clone();
                drop(state);
                self.persist(&result);
                let marker = self.task_dir(uuid).join("CANCEL");
                let _ = fs::write(&marker, b"1\n");
                if let Ok(mut children) = self.children.lock() {
                    if let Some(child) = children.get_mut(uuid) {
                        #[cfg(unix)]
                        {
                            let _ = unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                        }
                        #[cfg(not(unix))]
                        {
                            // Cooperative cancellation is driven by the marker
                            // file watcher in the worker; the grace thread below
                            // force-kills a stuck worker.
                            let _ = child;
                        }
                    }
                }
                if matches!(self.mode, ExecutionMode::Subprocess(_)) {
                    let children = Arc::clone(&self.children);
                    let uuid_owned = uuid.to_string();
                    thread::spawn(move || {
                        thread::sleep(std::time::Duration::from_secs(5));
                        if let Ok(mut children) = children.lock() {
                            if let Some(child) = children.get_mut(&uuid_owned) {
                                let _ = child.kill();
                            }
                        }
                    });
                }
                Ok(result)
            }
            state_name => Err(format!("cannot cancel task {uuid} in state {state_name:?}")),
        }
    }

    fn spawn_worker(self: &Arc<Self>, envelope: TaskEnvelope) {
        let ExecutionMode::Subprocess(exe) = &self.mode else {
            return;
        };
        let task_dir = self.task_dir(&envelope.uuid);
        let request_file = task_dir.join("request.json");
        let status_file = task_dir.join("status.json");
        let log_file = task_dir.join("agent.log");
        let stdout = match fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file)
        {
            Ok(file) => file,
            Err(err) => {
                self.finish_after_spawn_error(&envelope.uuid, format!("open log: {err}"));
                return;
            }
        };
        let stderr = match stdout.try_clone() {
            Ok(file) => file,
            Err(err) => {
                self.finish_after_spawn_error(&envelope.uuid, format!("clone log: {err}"));
                return;
            }
        };
        let mut command = Command::new(exe);
        command
            .arg("worker")
            .arg("--task-file")
            .arg(&request_file)
            .arg("--status-file")
            .arg(&status_file)
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        if let Some(password) = envelope.request.sudo_password() {
            command.env("FPT_SUDO_PASSWORD", password);
        }
        let child = command.spawn();
        match child {
            Ok(child) => {
                if let Ok(mut children) = self.children.lock() {
                    children.insert(envelope.uuid.clone(), child);
                }
                let scheduler = Arc::clone(self);
                let uuid = envelope.uuid.clone();
                thread::Builder::new()
                    .name(format!("fpt-agent-monitor-{uuid}"))
                    .spawn(move || scheduler.monitor_child(&uuid))
                    .expect("failed to spawn child monitor");
            }
            Err(err) => {
                self.finish_after_spawn_error(&envelope.uuid, format!("spawn worker: {err}"))
            }
        }
    }

    fn finish_after_spawn_error(&self, uuid: &str, message: String) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        let Some(kind) = state.tasks.get(uuid).map(|snapshot| snapshot.kind) else {
            return;
        };
        match kind {
            TaskKind::Scan => state.running_scanners = state.running_scanners.saturating_sub(1),
            TaskKind::Backup
            | TaskKind::Restore
            | TaskKind::Mount
            | TaskKind::Unmount
            | TaskKind::Index => {
                state.running_transfers = state.running_transfers.saturating_sub(1)
            }
        }
        let Some(snapshot) = state.tasks.get_mut(uuid) else {
            return;
        };
        snapshot.state = TaskState::Failed;
        snapshot.finished_at = Some(Utc::now().to_rfc3339());
        snapshot.message = Some(message);
        snapshot.exit_code = Some(1);
        let result = snapshot.clone();
        cv.notify_all();
        drop(state);
        self.persist(&result);
    }

    fn monitor_child(self: Arc<Self>, uuid: &str) {
        loop {
            thread::sleep(std::time::Duration::from_millis(100));
            let exited = {
                let Ok(mut children) = self.children.lock() else {
                    return;
                };
                let Some(child) = children.get_mut(uuid) else {
                    return;
                };
                match child.try_wait() {
                    Ok(Some(status)) => Some(Ok(status)),
                    Ok(None) => None,
                    Err(err) => Some(Err(err.to_string())),
                }
            };
            let Some(exit) = exited else {
                continue;
            };
            if let Ok(mut children) = self.children.lock() {
                children.remove(uuid);
            }

            let status_path = self.task_dir(uuid).join("status.json");
            let file_snapshot = read_json_file::<TaskStatusSnapshot>(&status_path).ok();
            let (lock, cv) = &*self.state;
            let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
            let Some(kind) = state.tasks.get(uuid).map(|snapshot| snapshot.kind) else {
                return;
            };
            match kind {
                TaskKind::Scan => state.running_scanners = state.running_scanners.saturating_sub(1),
                TaskKind::Backup
                | TaskKind::Restore
                | TaskKind::Mount
                | TaskKind::Unmount
                | TaskKind::Index => {
                    state.running_transfers = state.running_transfers.saturating_sub(1)
                }
            }
            let cancelled = state.cancelled.remove(uuid);
            let Some(snapshot) = state.tasks.get_mut(uuid) else {
                return;
            };
            if let Some(file_snapshot) = file_snapshot {
                snapshot.stats = file_snapshot.stats;
                snapshot.message = file_snapshot.message;
                snapshot.exit_code = file_snapshot.exit_code;
                if matches!(
                    file_snapshot.state,
                    TaskState::Completed
                        | TaskState::Failed
                        | TaskState::Killed
                        | TaskState::Stopped
                ) {
                    snapshot.state = file_snapshot.state;
                } else if cancelled {
                    snapshot.state = TaskState::Stopped;
                } else {
                    snapshot.state = TaskState::Failed;
                }
            } else if cancelled {
                snapshot.state = TaskState::Stopped;
                snapshot.message = Some("task cancelled".to_string());
            } else {
                snapshot.state = TaskState::Failed;
                snapshot.message = Some(match exit {
                    Ok(status) => format!("worker exited with {status}"),
                    Err(err) => format!("failed waiting for worker: {err}"),
                });
            }
            if cancelled {
                snapshot.state = TaskState::Stopped;
                snapshot.message = Some("task cancelled".to_string());
            }
            snapshot.finished_at = Some(Utc::now().to_rfc3339());
            let result = snapshot.clone();
            cv.notify_all();
            drop(state);
            self.persist(&result);
            append_log(
                &self.task_dir(uuid).join("agent.log"),
                &format!(
                    "finished: {:?} {}",
                    result.state,
                    result.message.clone().unwrap_or_default()
                ),
            );
            return;
        }
    }

    fn dispatch_loop(self: Arc<Self>) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            let index = state
                .pending
                .iter()
                .position(|envelope| self.can_run(&state, envelope));
            let Some(index) = index else {
                state = cv.wait(state).unwrap_or_else(|p| p.into_inner());
                continue;
            };
            let envelope = state.pending.remove(index).expect("valid index");
            match envelope.request.kind() {
                TaskKind::Scan => state.running_scanners += 1,
                TaskKind::Backup
                | TaskKind::Restore
                | TaskKind::Mount
                | TaskKind::Unmount
                | TaskKind::Index => state.running_transfers += 1,
            }
            let snapshot = state
                .tasks
                .get_mut(&envelope.uuid)
                .expect("queued task must exist");
            snapshot.state = TaskState::Starting;
            snapshot.started_at = Some(Utc::now().to_rfc3339());
            snapshot.message = Some("scheduler started task".to_string());
            let starting = snapshot.clone();
            let token = state
                .tokens
                .get(&envelope.uuid)
                .cloned()
                .unwrap_or_default();
            drop(state);
            self.persist(&starting);

            let scheduler = Arc::clone(&self);
            match &self.mode {
                ExecutionMode::InProcess => {
                    thread::Builder::new()
                        .name(format!("fpt-agent-{}", envelope.uuid))
                        .spawn(move || scheduler.run_task(envelope, token))
                        .expect("failed to spawn task thread");
                }
                ExecutionMode::Subprocess(_) => {
                    scheduler.spawn_worker(envelope);
                }
            }

            state = lock.lock().unwrap_or_else(|p| p.into_inner());
        }
    }

    fn can_run(&self, state: &State, envelope: &TaskEnvelope) -> bool {
        match envelope.request.kind() {
            TaskKind::Scan => state.running_scanners < self.max_scanners,
            TaskKind::Backup
            | TaskKind::Restore
            | TaskKind::Mount
            | TaskKind::Unmount
            | TaskKind::Index => state.running_transfers < self.max_transfers,
        }
    }

    fn run_task(self: Arc<Self>, envelope: TaskEnvelope, cancel: CancelToken) {
        let task_dir = self.task_dir(&envelope.uuid);
        let _ = fs::write(
            task_dir.join("agent.log"),
            format!(
                "{} starting task {} ({:?})\n",
                Utc::now().to_rfc3339(),
                envelope.uuid,
                envelope.request.kind()
            ),
        );
        let result = run_request(&envelope.request, &cancel, None);
        let mut snapshot = {
            let (lock, _) = &*self.state;
            let state = lock.lock().unwrap_or_else(|p| p.into_inner());
            state.tasks[&envelope.uuid].clone()
        };
        snapshot.finished_at = Some(Utc::now().to_rfc3339());
        if cancel.is_cancelled() {
            snapshot.state = TaskState::Stopped;
            snapshot.message = Some("task cancelled".to_string());
            snapshot.exit_code = Some(1);
            if let Ok(stats) = result {
                snapshot.stats = stats;
            }
        } else {
            match result {
                Ok(stats) => {
                    snapshot.state = TaskState::Completed;
                    snapshot.message = Some("task completed".to_string());
                    snapshot.stats = stats;
                    snapshot.exit_code = Some(0);
                }
                Err(err) => {
                    snapshot.state = TaskState::Failed;
                    snapshot.message = Some(err.to_string());
                    snapshot.exit_code = Some(1);
                }
            }
        }
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(task_dir.join("agent.log"))
            .and_then(|mut file| {
                use std::io::Write;
                writeln!(
                    file,
                    "{} finished: {:?} {}",
                    Utc::now().to_rfc3339(),
                    snapshot.state,
                    snapshot.message.clone().unwrap_or_default()
                )
            });

        {
            let (lock, cv) = &*self.state;
            let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
            match envelope.request.kind() {
                TaskKind::Scan => state.running_scanners = state.running_scanners.saturating_sub(1),
                TaskKind::Backup
                | TaskKind::Restore
                | TaskKind::Mount
                | TaskKind::Unmount
                | TaskKind::Index => {
                    state.running_transfers = state.running_transfers.saturating_sub(1)
                }
            }
            state.tokens.remove(&envelope.uuid);
            state.tasks.insert(envelope.uuid, snapshot.clone());
            cv.notify_all();
        }
        self.persist(&snapshot);
    }

    fn task_dir(&self, uuid: &str) -> PathBuf {
        self.runtime_dir.join(uuid)
    }

    fn persist(&self, snapshot: &TaskStatusSnapshot) {
        let path = self.task_dir(&snapshot.uuid).join("status.json");
        let _ = write_status_file(&path, snapshot);
    }
}

fn append_log(path: &std::path::Path, message: &str) {
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{} {message}", Utc::now().to_rfc3339());
    }
}

fn recover_tasks(runtime_dir: &PathBuf, state: &mut State) {
    let Ok(entries) = fs::read_dir(runtime_dir) else {
        return;
    };
    let mut recovered = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let request_path = dir.join("request.json");
        let Some(envelope) = read_json_file::<TaskEnvelope>(&request_path)
            .map_err(|err| log::warn!("skip unreadable agent task {}: {err}", dir.display()))
            .ok()
        else {
            continue;
        };
        let status_path = dir.join("status.json");
        let mut snapshot =
            read_json_file::<TaskStatusSnapshot>(&status_path).unwrap_or_else(|_| {
                TaskStatusSnapshot {
                    uuid: envelope.uuid.clone(),
                    kind: envelope.request.kind(),
                    state: TaskState::Created,
                    pid: None,
                    created_at: Utc::now().to_rfc3339(),
                    started_at: None,
                    finished_at: None,
                    message: Some("recovered task".to_string()),
                    exit_code: None,
                    stats: TaskStats::None,
                    request: envelope.request.clone(),
                }
            });
        snapshot.request = envelope.request.clone();
        snapshot.kind = envelope.request.kind();

        match snapshot.state {
            TaskState::Created => {
                snapshot.message = Some("recovered queued task".to_string());
                recovered.push((snapshot.created_at.clone(), envelope));
            }
            TaskState::Starting | TaskState::Running | TaskState::Stopping => {
                snapshot.state = TaskState::Failed;
                snapshot.finished_at = Some(Utc::now().to_rfc3339());
                snapshot.message = Some("agent restarted while task was running".to_string());
                snapshot.exit_code = Some(1);
                let _ = write_status_file(&status_path, &snapshot);
            }
            TaskState::Stopped | TaskState::Completed | TaskState::Failed | TaskState::Killed => {}
        }
        if state.tasks.contains_key(&snapshot.uuid) {
            log::warn!("duplicate recovered agent task UUID: {}", snapshot.uuid);
            continue;
        }
        state.tasks.insert(snapshot.uuid.clone(), snapshot);
    }
    recovered.sort_by(|a, b| a.0.cmp(&b.0));
    state
        .pending
        .extend(recovered.into_iter().map(|(_, envelope)| envelope));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::spec::{ScanTaskSpec, TaskRequest};
    use std::time::Duration;

    fn missing_scan(uuid: &str) -> TaskEnvelope {
        TaskEnvelope {
            uuid: uuid.to_string(),
            request: TaskRequest::Scan(ScanTaskSpec {
                source: "/definitely/missing".into(),
                agent_url: None,
                ctrl_dir: PathBuf::from("/tmp/fpt-scheduler-test/ctrl"),
                meta_dir: PathBuf::from("/tmp/fpt-scheduler-test/meta"),
                temp_dir: PathBuf::from("/tmp/fpt-scheduler-test/tmp"),
                workers: 1,
                writers: 1,
                follow_symlinks: false,
                scan_hidden: false,
                max_depth: None,
                scan_acl: false,
                scan_xattrs: false,
                scan_hardlinks: false,
                skip_block_devices: true,
                skip: Vec::new(),
                filters: Default::default(),
                prev_meta_dir: None,
                shard: false,
                shard_num: 1,
                shard_max_entries_copy: None,
                shard_max_entries_other: None,
                shard_max_size: None,
                smb_query_buffer_mb: 8,
                nfs_connections: 1,
                nfs_uid: None,
                nfs_gid: None,
                stats_only: false,
                failure_log_format: None,
                retry: Default::default(),
                event_callback: None,
                verbose: 0,
            }),
        }
    }

    fn wait_terminal(scheduler: &Scheduler, uuid: &str) -> TaskStatusSnapshot {
        for _ in 0..200 {
            let snapshot = scheduler.get(uuid).unwrap();
            if matches!(
                snapshot.state,
                TaskState::Completed | TaskState::Failed | TaskState::Stopped
            ) {
                return snapshot;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("task did not finish");
    }

    #[test]
    fn scheduler_runs_and_completes_tasks() {
        let tmp = tempfile::tempdir().unwrap();
        let scheduler = Arc::new(Scheduler::new(tmp.path(), 1, 1).unwrap());
        scheduler.start();
        scheduler.submit(missing_scan("task-1")).unwrap();
        let snapshot = wait_terminal(&scheduler, "task-1");
        assert_eq!(snapshot.state, TaskState::Failed);
        assert!(scheduler.logs("task-1").unwrap().contains("finished"));
    }

    #[test]
    fn scheduler_recovers_queued_and_fails_running_tasks() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let scheduler = Scheduler::new(tmp.path(), 1, 1).unwrap();
            scheduler.submit(missing_scan("task-queued")).unwrap();
            let running = scheduler.submit(missing_scan("task-running")).unwrap();
            let mut running_status = running;
            running_status.state = TaskState::Running;
            running_status.started_at = Some(Utc::now().to_rfc3339());
            write_status_file(
                &tmp.path().join("task-running").join("status.json"),
                &running_status,
            )
            .unwrap();
        }

        let scheduler = Arc::new(Scheduler::new(tmp.path(), 1, 1).unwrap());
        let queued = scheduler.get("task-queued").unwrap();
        assert_eq!(queued.state, TaskState::Created);
        let running = scheduler.get("task-running").unwrap();
        assert_eq!(running.state, TaskState::Failed);
        assert!(running
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("restarted"));

        scheduler.start();
        let queued = wait_terminal(&scheduler, "task-queued");
        assert_eq!(queued.state, TaskState::Failed);
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_scheduler_cancels_running_task() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let worker = tmp.path().join("worker.sh");
        fs::write(&worker, "#!/bin/sh\nsleep 30\n").unwrap();
        let mut perms = fs::metadata(&worker).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&worker, perms).unwrap();

        let scheduler = Arc::new(Scheduler::new_subprocess(tmp.path(), 1, 1, worker).unwrap());
        scheduler.start();
        scheduler.submit(missing_scan("task-long")).unwrap();
        for _ in 0..100 {
            let state = scheduler.get("task-long").unwrap().state;
            if state == TaskState::Starting {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let cancelled = scheduler.cancel("task-long").unwrap();
        assert_eq!(cancelled.state, TaskState::Stopping);
        let final_state = wait_terminal(&scheduler, "task-long");
        assert_eq!(final_state.state, TaskState::Stopped);
        assert!(tmp.path().join("task-long").join("agent.log").exists());
        assert!(tmp.path().join("task-long").join("CANCEL").exists());
    }

    #[test]
    fn scheduler_can_cancel_queued_task() {
        let tmp = tempfile::tempdir().unwrap();
        let scheduler = Arc::new(Scheduler::new(tmp.path(), 1, 1).unwrap());
        // Do not start the dispatcher: tasks remain queued.
        scheduler.submit(missing_scan("task-1")).unwrap();
        let snapshot = scheduler.cancel("task-1").unwrap();
        assert_eq!(snapshot.state, TaskState::Stopped);
    }
}
