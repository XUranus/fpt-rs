---
sidebar_position: 3
title: fpt-agent Reference
description: ProtectAgent task executor for fptserver
---

# fpt-agent Reference

`fpt-agent` is the ProtectAgent entry point. It can run as a long-lived daemon
with an in-process scheduler, or as a single-task worker for the legacy local
spawn path.

The daemon owns scanner/backup/restore execution and task concurrency; the
server submits jobs via JSON-RPC and mirrors task status.

**Source files:** `src/bin/fpt-agent.rs`, `src/agent/`

## Synopsis

```text
fpt-agent serve [OPTIONS]
fpt-agent serve --config <FILE>
fpt-agent worker --task-file <FILE> --status-file <FILE>
```

`--config` accepts the flat JSON service configuration described in
[Service Split](../concepts/service-split.md#configuration-files).

## Daemon Options

| Flag | Default | Description |
|---|---|---|
| `--host <HOST>` | `127.0.0.1` | Bind address |
| `--port <PORT>` | `3900` | JSON-RPC/HTTP port |
| `--runtime-dir <DIR>` | `/tmp/fpt-agent` | Task request/status/log files |
| `--max-scanners <N>` | `1` | Concurrent scan tasks |
| `--max-subtasks <N>` | `4` | Concurrent backup/restore tasks |
| `--tls-cert <FILE>` | — | TLS server certificate (PEM); enables HTTPS |
| `--tls-key <FILE>` | — | TLS server private key (PEM) |
| `--tls-client-ca <FILE>` | — | Require and verify client certificates (mTLS) |
| `--worker-exe <PATH>` | current exe | Worker binary used by the subprocess executor |

The scheduler keeps a FIFO queue, starts tasks only when the matching slot is
available, and writes `request.json`, `status.json`, and `agent.log` per task.

In the daemon (`fpt-agent serve`) each task runs in a dedicated
`fpt-agent worker` subprocess. This gives:

- cooperative cancellation: the scheduler sends `SIGTERM`, the worker turns it
  into a `CancelToken`, and scanner/local-copy/phase checkpoints stop early;
- a 5-second grace period before force-killing a stuck worker;
- per-task stdout/stderr isolation in `<runtime-dir>/<uuid>/agent.log`;
- crash isolation between concurrent tasks.

The library scheduler also supports an in-process mode for tests/embedding; that
mode can only cancel queued tasks.

### Cooperative Cancellation Checkpoints

The cancellation token is checked in:

- scanner traversal workers and metadata writers;
- local BIO copy producer/worker loops;
- backup phase boundaries;
- restore phase boundaries;
- AIO connect/phase boundaries and remote AIO per-entry/per-block loops;
- restore copy producer and per-file block loops.

The worker installs its cancellation token as a process-wide token so async AIO
tasks can observe it without threading a parameter through every transport.
After the 5-second grace period a stuck worker is still force-killed.

### Restart Recovery

On startup the scheduler scans `--runtime-dir`:

- `created` tasks are re-queued;
- `starting`/`running`/`stopping` tasks are marked `failed` with
  `agent restarted while task was running`;
- `completed`/`failed`/`stopped` tasks remain in history.

This keeps task UUIDs stable across agent restarts so ProtectServer can observe
the final state and release the corresponding FSM lease.

## JSON-RPC Methods

| Method | Params | Description |
|---|---|---|
| `task.submit` | `TaskEnvelope` | Submit with a caller-provided UUID |
| `task.create_scan` | `ScanTaskSpec` | Create a scan task |
| `task.create_backup` | `BackupTaskSpec` | Create a backup task |
| `task.create_restore` | `RestoreTaskSpec` | Create a restore task |
| `task.get` | `{uuid}` | Get task status |
| `task.list` | `{}` | List tasks |
| `task.logs` | `{uuid}` | Read task log |
| `task.cancel` / `task.stop` | `{uuid}` | Cancel queued or running task |
| `agent.health` | `{}` | Health snapshot |

`task.cancel` removes queued tasks immediately. For running tasks the daemon
signals cooperative cancellation and reports `stopped` after the worker exits
(or after the grace-period kill).

## TLS / mTLS

```bash
fpt-agent serve --host 0.0.0.0 --port 3900 \
  --tls-cert server.crt --tls-key server.key \
  --tls-client-ca ca.crt
```

Supplying `--tls-cert` + `--tls-key` enables HTTPS. Adding
`--tls-client-ca` requires every client to present a certificate signed by that
CA, so ProtectServer must be configured with a client certificate and key.

Send `SIGHUP` to reload the certificate, key, and client CA without restarting
the agent. Existing connections continue; new connections use the new material.

## Worker Arguments

| Flag | Description |
|---|---|
| `--task-file <FILE>` | JSON `TaskEnvelope` written by ProtectServer |
| `--status-file <FILE>` | `TaskStatusSnapshot` updated by the agent |

## Relationship to fptserver

```mermaid
graph LR
    PM[fptserver<br/>ProtectServer] -->|task.submit JSON-RPC| A[fpt-agent serve]
    A --> Q[in-process scheduler]
    Q --> W1[worker subprocess]
    Q --> W2[worker subprocess]
    PM -->|task.get polling| A
```

With `fptserver --agent-url http://host:3900`, ProtectServer submits tasks to
the daemon and polls status. Without `--agent-url`, it falls back to spawning a
single-task worker process. The fallback locates the executable in this order:

1. `--agent-bin <PATH>`
2. `FPT_AGENT_BIN` environment variable
3. `fpt-agent` next to the running `fptserver` executable
4. `fpt-agent` from `PATH`

## Task Specifications

The wire types live in `src/agent/spec.rs`:

- `TaskEnvelope { uuid, request }`
- `TaskRequest::{Scan, Backup, Restore}`
- Restore requests may carry `protection_id`, `copy_id`, or `copy_name`; the
  server resolves these into a read-only FSM lease and replaces `copy_source`.
- Backup requests may carry FSM fields:
  - `protection_id` — server repository namespace;
  - `copy_name` — server-allocated `COPY_{FORMAT}_{TYPE}_{uuid}`;
  - `capacity_hint` — optional capacity reservation hint;
  - `retention_secs` — server-side copy retention duration.
- `TaskStatusSnapshot { state, pid, stats, request, ... }`
- `TaskState::{Created, Starting, Running, Stopping, Stopped, Completed, Failed, Killed}`

`TaskEnvelope` and `TaskStatusSnapshot` are shared by both binaries through the
`fpt::agent` library module.
