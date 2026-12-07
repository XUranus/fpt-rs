---
sidebar_position: 2
title: fptserver Reference
description: Complete reference for the fptserver RPC and REST API server
---

# fptserver Reference

`fptserver` is the ProtectServer entry point. It exposes backup, restore, and
scan operations as JSON-RPC and REST API endpoints. With `--agent-url` it
submits tasks to a long-lived `fpt-agent serve` scheduler over JSON-RPC and
polls status; without it, it can spawn a single-task worker for development.
The server owns the control plane; the agent owns scanner/backup/restore
execution and concurrency.

**Source files:** `src/bin/fptserver.rs`, `src/bin/fptserver/cli.rs`,
`src/bin/fptserver/api.rs`, `src/bin/fpt-agent.rs`, `src/agent/`

## Synopsis

```text
fptserver [OPTIONS]
fptserver --config <FILE> [OPTIONS]
fpt-agent worker --task-file <FILE> --status-file <FILE>
```

All options can also be supplied as a flat JSON config file; see
[Service Split](../concepts/service-split.md#configuration-files).

## CLI Flags

The CLI is defined in `src/bin/fptserver/cli.rs`:

```rust
#[derive(Parser, Debug)]
#[command(author, version, about = "Fpt ProtectServer")]
pub(crate) struct Cli {
    #[arg(long, default_value = "127.0.0.1")]
    pub(crate) host: String,

    #[arg(long, default_value_t = 3000)]
    pub(crate) port: u16,

    #[arg(long, default_value = "/tmp/fptserver")]
    pub(crate) runtime_dir: PathBuf,

    #[arg(long, default_value_t = 1)]
    pub(crate) max_scanners_count: usize,

    #[arg(long, default_value_t = 4)]
    pub(crate) max_subtasks_count: usize,

    /// Path to the ProtectAgent executable (defaults to sibling `fpt-agent`).
    #[arg(long)]
    pub(crate) agent_bin: Option<PathBuf>,

    /// Enable FSM-managed repositories rooted at this directory.
    #[arg(long)]
    pub(crate) fsm_root: Option<PathBuf>,

    /// Directory for durable FSM lease state (default: `<fsm-root>/.fsm`).
    #[arg(long)]
    pub(crate) fsm_state_dir: Option<PathBuf>,

    /// Periodic FSM GC interval in seconds (0 disables; default 3600).
    #[arg(long, default_value_t = 3600)]
    pub(crate) gc_interval_secs: u64,
}
```

| Flag                       | Default          | Description                                |
|----------------------------|------------------|--------------------------------------------|
| `--host <HOST>`            | `127.0.0.1`     | Bind address                               |
| `--port <PORT>`            | `3000`           | Listen port                                |
| `--runtime-dir <DIR>`      | `/tmp/fptserver` | Directory for task files, logs, status      |
| `--max-scanners-count <N>` | `1`              | Max concurrent scanner tasks               |
| `--max-subtasks-count <N>` | `4`              | Max concurrent subtask processes           |
| `--agent-url <URL>`        | disabled         | Submit tasks to a long-lived `fpt-agent serve` daemon |
| `--agent-ca <FILE>`        | system roots     | CA used to verify the agent TLS certificate |
| `--agent-cert <FILE>`      | —                | Client certificate for agent mTLS |
| `--agent-key <FILE>`       | —                | Client private key for agent mTLS |
| `--agent-bin <PATH>`       | sibling `fpt-agent` | Local worker executable or `FPT_AGENT_BIN` |
| `--fsm-url <URL>`          | disabled         | Use a standalone `fpt-fsm` service |
| `--fsm-token <TOKEN>`      | disabled         | Bearer token for the standalone FSM |
| `--fsm-ca <FILE>`          | system roots     | CA used to verify the FSM TLS certificate |
| `--fsm-cert <FILE>`        | —                | Client certificate for FSM mTLS |
| `--fsm-key <FILE>`         | —                | Client private key for FSM mTLS |
| `--rpc-token <TOKEN>`      | disabled         | Legacy admin Bearer token for `/rpc` |
| `--rpc-tokens-file <FILE>` | disabled         | Role tokens for `/rpc` |
| `--audit-log <FILE>`       | disabled         | JSON-lines audit log for `/rpc` |
| `--tls-cert <FILE>`        | —                | TLS certificate for the ProtectServer HTTP server |
| `--tls-key <FILE>`         | —                | TLS private key for the ProtectServer HTTP server |
| `--tls-client-ca <FILE>`   | —                | Require client certificates on ProtectServer |

When TLS is enabled, `SIGHUP` reloads the certificate, key, and client CA.
| `--fsm-root <DIR>`         | disabled         | Enable embedded FSM repositories under this root |
| `--fsm-state-dir <DIR>`    | `<root>/.fsm`    | Durable lease state directory |
| `--fsm-quota-gb <N>`       | `0`              | Admission quota per repository (0 unlimited) |
| `--fsm-auto-grow-threshold-percent <N>` | `0` | Auto-grow threshold (0 disabled) |
| `--fsm-auto-grow-step-gb <N>` | `1`          | Auto-grow step |
| `--fsm-auto-grow-max-gb <N>` | `0`            | Auto-grow cap (0 = quota) |
| `--fsm-project-quota-mount <DIR>` | —         | XFS mountpoint for project hard quotas |
| `--gc-interval-secs <N>`   | `3600`           | Periodic expiration scan (`0` disables) |
| `--fsm-backend <KIND>`     | `dir`            | `dir`, `nfs`, or `smb` |
| `--fsm-nfs-host <HOST>`    | —                | Advertised NFS host (required for `nfs`) |
| `--fsm-nfs-clients <SPEC>` | `*`              | NFS client restriction |
| `--fsm-nfs-options <OPT>`  | `rw,sync,no_subtree_check,insecure,root_squash` | NFS export options |
| `--fsm-exports-file <FILE>`| `/etc/exports.d/fpt-managed.exports` | Managed exports file |
| `--fsm-nfs-no-manage-exports` | off           | Do not write exports or run `exportfs` |
| `--fsm-smb-host <HOST>`    | —                | Advertised SMB host (required for `smb`) |
| `--fsm-smb-share <NAME>`   | `fpt`            | Managed Samba share |
| `--fsm-smb-user <USER>`    | —                | SMB username used by agents |
| `--fsm-smb-password-ref <REF>` | `env:FPT_SMB_PASSWORD` | `env:NAME`, `file:PATH`, or literal |
| `--fsm-smb-no-manage-share`| off              | Do not run `net conf`/`smbcontrol` |
| `--fsm-image-size-gb <N>`  | `10`             | Virtual size for new qcow2 volumes |
| `--fsm-image-fs <FS>`      | `xfs`            | `xfs` or `ext4` |
| `--fsm-image-format <FMT>` | `qcow2`          | Container format for qemu-img/qemu-nbd |
| `--fsm-image-mount-options <OPT>` | `noatime` | Mount options |
| `--fsm-image-no-manage`    | off              | Skip qemu-nbd/mount, use existing mount dirs |
| `--fsm-image-access <KIND>`| `local`          | `local`, `nfs`, or `smb` access for image volumes |
| `--fsm-smb-force-user <USER>` | —             | Samba `force user` for share writes |
| `--pm-db <PATH>`           | disabled         | Enable ProtectManager SQLite database |
| `--sla-tick-secs <N>`      | `5`              | SLA scheduler tick interval |
| `--pm-token <TOKEN>`       | disabled         | Require Bearer token for all `/pm` endpoints |

## Copy RPCs

| Method | Params | Description |
|---|---|---|
| `copy.list` | `{ "protection_id": "..." }` | List retained FSM backup copies |
| `copy.delete` | `{ "lease_id": "..." }` | Delete a retained copy |

## FSM Resource Orchestration

When started with `--fsm-root`, the server provisions backup storage through the
FSM before spawning the agent:

1. Generate the task UUID and call `FsManager::prepare` with
   `protection_id = params.protection_id` (or `"default"`).
2. The FSM allocates `copy_id` and `COPY_{FORMAT}_{TYPE}_{copy_id}`.
3. Override `target` with the copy parent and inject `copy_name` into the agent
   task.
4. Spawn `fpt-agent worker`. If spawning fails, abort and delete the copy.
5. On successful completion, `finalize` and `release` the lease. Data is
   **retained** for restore/resume; retention deletes it later via
   `destroy_copy`.

Backup requests may supply:

| Field | Purpose |
|---|---|
| `protection_id` | Repository namespace for the copy (default `"default"`) |
| `capacity_hint` | Optional capacity reservation hint in bytes |
| `retention_secs` | Retention duration from prepare time (`0` = eligible immediately) |
| `copy_name` | Pre-allocated copy name; skips FSM prepare when set |
| `resume` | Existing copy to resume; skips FSM prepare when set |

Lease state is persisted to `<fsm-root>/.fsm/leases/<lease_id>.json` by default.
On restart, active leases become `orphaned`; missing copies become `failed`.
Neither transition deletes data.

The backend is selected with `--fsm-backend`:

- `dir` — server-local repository (default; no export management);
- `nfs` — directory repo + managed NFSv3 export (`exportfs`);
- `smb` — directory repo + managed Samba share (`net conf` + `smbcontrol`);
- `qcow2` — one qcow2/raw image per protection, exposed through qemu-nbd and
  mounted under `<root>/mnt/<protection>`.

NFS/SMB/export and image management require root (or equivalent privileges).
Use the corresponding `--fsm-*-no-manage-*` flags when resources are managed
externally. The qcow2 backend currently returns a local access path and is
intended for a co-located agent.

## Server Architecture

```mermaid
graph TB
    subgraph "fptserver process"
        AXUM[Axum HTTP Server]
        STATE["AppState (Arc&lt;RwLock&lt;HashMap&lt;String, ManagedTask&gt;&gt;&gt;)"]
        DISPATCH[dispatch_rpc]
    end

    subgraph "ProtectAgent"
        DAEMON["fpt-agent serve"]
        Q["in-process scheduler"]
        W1["worker subprocess"]
        WN["worker subprocess"]
    end

    subgraph "Runtime Directory"
        D1["/tmp/fptserver/uuid-1/"]
        D2["/tmp/fptserver/uuid-2/"]
    end

    DISPATCH -->|task.submit / task.get| DAEMON
    DAEMON --> Q
    Q --> W1
    Q --> WN
    AXUM -->|POST /rpc| DISPATCH
    AXUM -->|GET /tasks/:uuid/status| STATE
    DISPATCH -->|spawn| W1
    DISPATCH -->|spawn| W2
    DISPATCH -->|spawn| WN
    W1 --> D1
    W2 --> D2
    D1 -->|request.json, status.json, worker.log| STATE
```

## REST API

Routes are registered in `main()`:

```rust
let app = Router::new()
    .route("/rpc", post(handle_rpc))
    .route("/health", get(get_health))
    .route("/tasks", get(get_tasks))
    .route("/tasks/:uuid", get(get_task))
    .route("/tasks/:uuid/status", get(get_task_status))
    .route("/tasks/:uuid/logs", get(get_task_logs))
    .route("/fsm/leases", get(get_fsm_leases))
    .route("/fsm/leases/:lease_id", get(get_fsm_lease))
    .route("/fsm/leases/:lease_id", delete(destroy_fsm_lease))
    .route("/fsm/leases/:lease_id/release", post(release_fsm_lease))
    .route("/fsm/leases/:lease_id/retention", post(set_fsm_retention))
    .route("/fsm/gc", post(run_fsm_gc))
    .with_state(state.clone());
```

### Health Check

```http
GET /health
```

**Response:**

```json
{
  "status": "ok",
  "runtime_dir": "/tmp/fptserver",
  "max_scanners_count": 1,
  "max_subtasks_count": 4
}
```

### List All Tasks

```http
GET /tasks
```

**Response:** Array of `TaskStatusSnapshot` objects, sorted by `created_at`.

### Get Task Status

```http
GET /tasks/:uuid
GET /tasks/:uuid/status
```

**Response:** `TaskStatusSnapshot` object. The snapshot is refreshed from the
status file on disk before returning.

### Get Task Logs

```http
GET /tasks/:uuid/logs
```

**Response:** Plain text log output from the worker process.

### ProtectManager API

Enabled by `--pm-db`:

| Endpoint | Method | Description |
|---|---|---|
| `/pm/hosts` | GET / POST | List / register hosts |
| `/pm/hosts/:id` | PUT / DELETE | Update / delete a host |
| `/pm/protections` | GET / POST | List / create protections |
| `/pm/protections/:id` | PUT / DELETE | Update / delete a protection |
| `/pm/protections/:id/backup` | POST | Trigger a backup now |
| `/pm/slas` | GET / POST | List / create SLAs |
| `/pm/slas/:id` | PUT / DELETE | Update / delete an SLA |
| `/pm/jobs` | GET | List job records |
| `/pm/jobs/:id` | GET | Get one job record |

`--pm-token` enables Bearer-token authentication:

```http
Authorization: Bearer <token>
```

or `X-FPT-Token: <token>`. Unauthenticated `/pm` requests return `401`.

See [ProtectManager](../concepts/protect-manager.md) for the data model and SLA
flow.

### FSM Lease and Retention API

| Endpoint | Method | Description |
|---|---|---|
| `/fsm/leases` | GET | List leases |
| `/fsm/leases/:lease_id` | GET | Get one lease |
| `/fsm/leases/:lease_id/release` | POST | Release runtime resources, keep data |
| `/fsm/leases/:lease_id` | DELETE | Destroy the copy (only released/failed/orphaned) |
| `/fsm/leases/:lease_id/retention` | POST | Set retention deadline |
| `/fsm/gc` | POST | Run an expiration scan now |
| `/fsm/repos/:repo_id/detach` | POST | Detach repo runtime resources |
| `/fsm/repos/:repo_id/grow` | POST | Grow an image-backed repo |
| `/fsm/repos/:repo_id` | DELETE | Destroy repo and all copies |

Set retention with either an absolute deadline or a duration:

```json
{ "retention_until_unix": 1767225600 }
```

```json
{ "retention_secs": 604800 }
```

`POST /fsm/gc` returns:

```json
{
  "scanned": 4,
  "destroyed": ["<lease-id>"],
  "skipped_active": 1,
  "skipped_not_due": 2,
  "failures": []
}
```

Only non-active leases with an expired `retention_until_unix` are destroyed.
Leases without a retention deadline are retained indefinitely.

## JSON-RPC API

All RPC calls go to `POST /rpc` with a JSON-RPC 2.0 request body.

### Request Format

```rust
#[derive(Debug, Serialize, Deserialize)]
struct RpcRequest {
    jsonrpc: Option<String>,   // "2.0"
    id: Option<Value>,
    method: String,
    params: Value,
}
```

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "task.create_scan",
  "params": { ... }
}
```

### Response Format

```rust
#[derive(Debug, Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,        // "2.0"
    id: Option<Value>,
    result: Option<Value>,
    error: Option<RpcError>,
}

#[derive(Debug, Serialize)]
struct RpcError {
    code: i64,
    message: String,
}
```

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": { ... }
}
```

### RPC Methods

The `dispatch_rpc()` function routes by method name:

```rust
async fn dispatch_rpc(state: AppState, request: &RpcRequest) -> Result<Value, (i64, String)> {
    match request.method.as_str() {
        "task.create_scan"    => { /* parse ScanTaskSpec, spawn_task */ }
        "task.create_backup"  => { /* parse BackupTaskSpec, spawn_task */ }
        "task.create_restore" => { /* parse RestoreTaskSpec, spawn_task */ }
        "task.stop"           => { /* signal SIGTERM */ }
        "task.kill"           => { /* signal SIGKILL */ }
        "task.get"            => { /* read status snapshot */ }
        "task.list" | "task.all" => { /* list all snapshots */ }
        other => Err((-32601, format!("unknown method: {other}"))),
    }
}
```

#### `task.create_scan`

Create a new scan task.

**Params:** `ScanTaskSpec`

```json
{
  "source": "/opt/dataset",
  "ctrl_dir": "/tmp/fpt/ctrl",
  "meta_dir": "/tmp/fpt/meta",
  "temp_dir": "/tmp/fpt/cache",
  "workers": 8,
  "writers": 1,
  "follow_symlinks": false,
  "scan_hidden": false,
  "max_depth": null,
  "scan_acl": false,
  "scan_xattrs": false,
  "scan_hardlinks": false,
  "skip_block_devices": true,
  "skip": [],
  "filters": {
    "include_dir_patterns": [],
    "include_file_patterns": [],
    "exclude_dir_patterns": [],
    "exclude_file_patterns": []
  },
  "prev_meta_dir": null,
  "shard": false,
  "shard_num": 16,
  "stats_only": false,
  "failure_log_format": null,
  "retry": {
    "operation_retries": 3,
    "retry_delay_ms": 1000,
    "retry_backoff": 1.0,
    "retry_max_delay_ms": 1000,
    "retry_jitter": 0.0
  },
  "verbose": 0
}
```

**Result:** `CreateTaskResponse`

#### `task.create_backup`

Create a new backup task.

**Params:** `BackupTaskSpec`

```json
{
  "source": "/opt/dataset",
  "target": "/backup/dataset",
  "agent_url": "http://10.0.0.12:3900",
  "format": "common",
  "incremental_base": null,
  "temp_dir": "/tmp/fpt",
  "scan_workers": 8,
  "scan_writers": 1,
  "jobs": 4,
  "aggregate": {
    "enabled": false,
    "layout": "shard",
    "blob_size_mb": 64,
    "threshold_kb": 1024,
    "shard_count": 16
  },
  "hardlink": false,
  "delete": false,
  "mtime": false,
  "scan_filters": { ... },
  "nfs_connections": 32,
  "smb_connections": 4,
  "smb_copy_tasks": 0,
  "buffer_size_kb": 1024,
  "failure_log_format": null,
  "retry": { ... },
  "verbose": 0
}
```

If `agent_url` is present, ProtectServer routes this task to that Agent using the
configured `--agent-ca/--agent-cert/--agent-key` TLS material. Otherwise it uses
the global `--agent-url`, falling back to a local worker process.

**Result:** `CreateTaskResponse`

#### `task.create_restore`

Create a new restore task.

**Params:** `RestoreTaskSpec`

```json
{
  "copy_source": "/backup/copy1",
  "target": "/restore",
  "agent_url": "http://10.0.0.12:3900",
  "policy": "replace",
  "temp_dir": "/tmp/fpt",
  "jobs": 4,
  "paths": [],
  "nfs_connections": 32,
  "verbose": 0
}
```

When FSM is enabled, a restore can attach a retained copy by id instead of
using a path:

```json
{
  "copy_source": "/unused",
  "target": "/restore",
  "protection_id": "prot-1",
  "copy_name": "COPY_COMMON_FULL_<uuid>"
}
```

ProtectServer creates a read-only restore lease, builds the NFS/SMB/local copy
source endpoint from the backend, and releases the lease after the restore.
`copy_id` may be used instead of `copy_name`. Restore leases never delete the
shared copy.

**Result:** `CreateTaskResponse`

#### `task.stop`

Stop a task. For an Agent-routed task, sends `task.cancel` to the Agent that
executed it. The agent
cancels queued tasks immediately; running tasks receive cooperative
cancellation via `SIGTERM` and a 5-second grace period before force-kill. The
local-spawn fallback sends `SIGTERM` to the worker process.

**Params:** `{ "uuid": "<task-uuid>" }`

**Result:** `TaskStatusSnapshot` with state set to `stopping`.

#### `task.kill`

Kill a task. With `--agent-url`, this maps to the same agent cancellation as
`task.stop` (worker process termination). The local-spawn fallback sends
`SIGKILL` to the worker process.

**Params:** `{ "uuid": "<task-uuid>" }`

**Result:** `TaskStatusSnapshot` with state set to `killed`.

#### `task.get`

Get the current status of a task.

**Params:** `{ "uuid": "<task-uuid>" }`

**Result:** `TaskStatusSnapshot`

#### `task.list` / `task.all`

List all known tasks.

**Result:** Array of `TaskStatusSnapshot`

## Task Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Created: task.create_*
    Created --> Starting: worker spawned
    Starting --> Running: worker writes Running to status.json
    Running --> Completed: task finished OK
    Running --> Failed: task error or worker crash
    Running --> Stopping: task.stop (SIGTERM)
    Stopping --> Stopped: worker exits
    Running --> Killed: task.kill (SIGKILL)
    Failed --> [*]
    Completed --> [*]
    Stopped --> [*]
    Killed --> [*]
```

### Task States

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TaskState {
    Created,    // Task registered, worker not yet spawned
    Starting,   // Worker process spawned, initializing
    Running,    // Worker is actively executing
    Stopping,   // Graceful stop requested (SIGTERM sent)
    Stopped,    // Worker exited after stop request
    Completed,  // Task finished successfully
    Failed,     // Task encountered an error
    Killed,     // Worker process was force-killed (SIGKILL)
}
```

### Task Types

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TaskKind {
    Scan,
    Backup,
    Restore,
}
```

### TaskStatusSnapshot

The status snapshot returned by most endpoints:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TaskStatusSnapshot {
    uuid: String,
    kind: TaskKind,
    state: TaskState,
    pid: Option<u32>,
    created_at: String,           // RFC 3339
    started_at: Option<String>,
    finished_at: Option<String>,
    message: Option<String>,
    exit_code: Option<i32>,
    stats: TaskStats,
    request: TaskRequest,
}
```

### Task Stats Types

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TaskStats {
    None,
    Scan {
        total_files: u64,
        total_dirs: u64,
        total_size_bytes: u64,
        failed_files: u64,
        failed_dirs: u64,
    },
    Transfer {
        total_files: u64,
        total_dirs: u64,
        total_bytes: u64,
        failed_files: u64,
        failed_dirs: u64,
        subtasks_ok: usize,
        subtasks_failed: usize,
    },
}
```

## Task Spawning

When `task.create_*` is called, the server:

1. **Enforces limits** -- checks `max_scanners_count` and `max_subtasks_count`
   against currently active tasks:

```rust
async fn enforce_limits(state: &AppState, kind: TaskKind) -> Result<(), String> {
    match kind {
        TaskKind::Scan if running_scanners >= state.config.max_scanners_count =>
            Err(format!("scanner limit reached: {running_scanners}/{}", ...)),
        TaskKind::Backup | TaskKind::Restore if running_subtasks >= state.config.max_subtasks_count =>
            Err(format!("subtask limit reached: {running_subtasks}/{}", ...)),
        _ => Ok(()),
    }
}
```

2. **Creates task directory** -- `{runtime_dir}/{uuid}/`
3. **Writes request.json** -- the full `TaskEnvelope` with uuid and request
4. **Dispatches the task**
   - `--agent-url`: `task.submit` JSON-RPC to `fpt-agent serve`
   - local fallback: spawn `fpt-agent worker --task-file ... --status-file ...`
5. **Registers ManagedTask** -- stores in the shared `AppState` HashMap
6. **Monitors the task**
   - daemon mode: poll `task.get` and mirror status locally
   - local fallback: wait for worker exit

```rust
// daemon mode
let snapshot = agent_client.submit(&envelope).await?;

// local fallback
let mut child = Command::new(exe)
    .arg("worker")
    .arg("--task-file").arg(&request_file)
    .arg("--status-file").arg(&status_file)
    .stdout(Stdio::from(stdout))
    .stderr(Stdio::from(stderr))
    .spawn()?;

tokio::spawn(async move {
    let exit = child.wait().await;
    reconcile_task_exit(state, &task_id, exit).await;
});
```

## Worker Process

When `fpt-agent` is invoked with the `worker` subcommand, it runs a single task:

```rust
pub fn run_worker(args: WorkerArgs) -> Result<(), Box<dyn std::error::Error>> {
    let envelope: TaskEnvelope = read_json_file(&args.task_file)?;
    let mut snapshot = TaskStatusSnapshot { state: TaskState::Starting, ... };
    write_status_file(&args.status_file, &snapshot)?;

    snapshot.state = TaskState::Running;
    write_status_file(&args.status_file, &snapshot)?;

    let result = match &envelope.request {
        TaskRequest::Scan(spec) => run_scan_task(spec),
        TaskRequest::Backup(spec) => run_backup_task(spec),
        TaskRequest::Restore(spec) => run_restore_task(spec),
    };

    match result {
        Ok(stats) => { snapshot.state = TaskState::Completed; snapshot.stats = stats; }
        Err(err) => { snapshot.state = TaskState::Failed; snapshot.message = Some(err); }
    }
    write_status_file(&args.status_file, &snapshot)?;
}
```

### Scan Task Execution

The `run_scan_task()` function dispatches by `DataLocation` variant:

```rust
fn run_scan_task(spec: &ScanTaskSpec) -> Result<TaskStats, Box<dyn std::error::Error>> {
    let location = parse_data_location(&spec.source, ...)?;
    let scan_option = ScanOption::new(spec.ctrl_dir.clone(), spec.meta_dir.clone())
        .worker_count(spec.workers)
        .writer_count(spec.writers)
        .follow_symlinks(spec.follow_symlinks)
        .scan_hidden(spec.scan_hidden)
        // ... many more options
        ;

    match location {
        DataLocation::Local(path) => {
            let mut scanner = Scanner::new(scan_option);
            scanner.enqueue_path(path)?;
            let running = scanner.start()?;
            while !running.complete() { std::thread::sleep(Duration::from_millis(200)); }
            // collect stats
        }
        #[cfg(feature = "nfs")]
        DataLocation::Nfs(loc) => {
            let rt = tokio::runtime::Builder::new_multi_thread().build()?;
            rt.block_on(fpt::nfs::scanner::run_nfs_scan(&loc, scan_option))?;
        }
        #[cfg(feature = "smb")]
        DataLocation::Smb(loc) => {
            let rt = tokio::runtime::Builder::new_multi_thread().build()?;
            rt.block_on(fpt::smb::scanner::run_smb_scan(&loc, scan_option))?;
        }
    }
}
```

### Backup Task Execution

The `run_backup_task()` function builds a `BackupJobConfig` and runs
`FileBackupJob`:

```rust
fn run_backup_task(spec: &BackupTaskSpec) -> Result<TaskStats, Box<dyn std::error::Error>> {
    let source = parse_data_location(&spec.source, ...)?;
    let target = parse_data_location(&spec.target, ...)?;
    let aggregate_config = if aggregate_enabled {
        AggregateConfig::enabled().layout(...).max_blob_size(...).file_threshold(...)
    } else {
        AggregateConfig::default()
    };
    let config = BackupJobConfig {
        source, target, format_tag, type_tag, temp_config,
        scan_config, aggregate_config,
        enable_hardlink: spec.hardlink && !aggregate_enabled,
        enable_delete: spec.delete && !aggregate_enabled,
        enable_mtime: spec.mtime && !aggregate_enabled,
        max_concurrent_subtasks: spec.jobs,
        copy_buffer_size: (spec.buffer_size_kb * 1024).clamp(256 * 1024, 4 * 1024 * 1024),
        // ...
    };
    let result = FileBackupJob::new(config).run()?;
    Ok(TaskStats::Transfer { total_files, total_dirs, total_bytes, subtasks_ok, ... })
}
```

## Task Runtime Structure

Each task gets a directory under `runtime_dir`:

```text
/tmp/fptserver/<uuid>/
    request.json    # TaskEnvelope (uuid + TaskRequest)
    status.json     # Current TaskStatusSnapshot (updated by worker)
    worker.log      # Worker stdout/stderr (appended)
```

In daemon mode, the request is sent as `task.submit` with the same envelope and
the agent keeps its own per-task directory under its `--runtime-dir`. In local
fallback mode, the worker process is spawned as:

```text
fpt-agent worker --task-file <dir>/request.json --status-file <dir>/status.json
```

## Error Codes

| Code     | Meaning                              |
|----------|--------------------------------------|
| `-32600` | Invalid request                      |
| `-32601` | Method not found                     |
| `-32602` | Invalid params                       |
| `-32603` | Internal JSON error                  |
| `-32000` | I/O error                            |
| `-32001` | Task limit exceeded                  |
| `-32004` | Task not found                       |
| `-32005` | Task has no live pid                 |
| `-32007` | Failed to signal task                |

## Examples

### Start the Server

```bash
fptserver --host 0.0.0.0 --port 8080 --runtime-dir /var/fptserver \
    --max-scanners-count 2 --max-subtasks-count 8
```

### Create a Backup Task (curl)

```bash
curl -X POST http://localhost:8080/rpc \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "task.create_backup",
    "params": {
      "source": "/opt/data",
      "target": "/backup/data",
      "format": "common",
      "jobs": 4,
      "verbose": 1
    }
  }'
```

### Create an NFS Scan Task

```bash
curl -X POST http://localhost:8080/rpc \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 2,
    "method": "task.create_scan",
    "params": {
      "source": "nfs://192.168.1.10/export?sub=/data",
      "ctrl_dir": "/tmp/fpt/ctrl",
      "meta_dir": "/tmp/fpt/meta",
      "nfs_connections": 32,
      "workers": 16,
      "scan_hardlinks": true,
      "verbose": 1
    }
  }'
```

### Poll Task Status

```bash
curl http://localhost:8080/tasks/<uuid>/status
```

### Get Task Logs

```bash
curl http://localhost:8080/tasks/<uuid>/logs
```

### Stop a Task

```bash
curl -X POST http://localhost:8080/rpc \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 3,
    "method": "task.stop",
    "params": { "uuid": "<task-uuid>" }
  }'
```

## v2 Task Spec Additions

Backup tasks accept:

- `sync` — fsync copied files/manifest;
- `verify` — verify copied content (local source + local/remote target);
- `resume` — path to an existing COPY directory for resume.

Restore tasks accept:

- `sync` — fsync restored files;
- `verify` — verify restored content against the copy;
- `protection_id` / `copy_id` / `copy_name` — attach an FSM-managed copy with a
  read-only restore lease.

Example:

```json
{
  "kind": "backup",
  "source": "/data",
  "target": "nfs://127.0.0.1/opt/dataset?sub=backup&uid=1000&gid=1000",
  "format": "common",
  "sync": true,
  "verify": true
}
```
