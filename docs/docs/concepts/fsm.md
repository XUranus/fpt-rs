---
title: Filesystem Manager (FSM)
description: Storage and lease lifecycle for ProtectServer
---

# Filesystem Manager (FSM)

The Filesystem Manager (`src/storage/`) owns storage resources on ProtectServer. It
decouples backup execution from mounting disks, creating filesystems, exporting
NFS/SMB shares, and cleaning up runtime resources.

ProtectAgent executes scan/backup/restore and writes data through the access
endpoints returned by the FSM. The FSM never scans files or writes backup data.

## Responsibilities

| FSM owns | Agent owns |
|---|---|
| Volume/image allocation | Source scanning |
| Filesystem creation/mount | Backup/restore data transfer |
| NFS/SMB export setup | Subtask scheduling and concurrency |
| Capacity/quota checks | Content verification (`--verify`) |
| Lease lifecycle and expiry | Local agent scratch/mount cleanup |
| Release vs retention/GC | Reporting job statistics |

## Lease Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Preparing: prepare(job)
    Preparing --> Ready: resource ready
    Preparing --> Failed: backend error
    Ready --> InUse: activate
    Ready --> Released: release
    Ready --> Failed: abort
    InUse --> Finalizing: finalize
    InUse --> Failed: abort
    Finalizing --> Released: release
    Finalizing --> Failed: abort
    Failed --> Released: release
    Orphaned --> Released: release after restart
    Released --> [*]: destroy_copy (retention)
```

`orphaned` is assigned at startup to leases that were `preparing`, `ready`,
`in_use`, or `finalizing` when the server stopped. Their data is retained;
release and destroy still work, but they are never considered active again.

Key semantics:

- `prepare` is idempotent per `job_id`: repeated calls return the same lease.
- `release` disables runtime access (export/mount) but **keeps the copy data**.
- `destroy_copy` deletes data and is only allowed after `release`/failure; it is
  the retention/GC step.
- `abort` releases and optionally deletes an incomplete copy.

This distinction is required for permanent incremental backups and aggregate
incremental chains, where deleting a copy at job completion would destroy the
base for later restores.

## API

```rust
use fpt::storage::{AccessMode, DirBackend, FsManager, Operation, PrepareRequest};

let backend = DirBackend::new("/srv/fpt/repos")?;
let fsm = FsManager::new(backend);

let lease = fsm.prepare(PrepareRequest {
    job_id: "job-1".into(),
    protection_id: "prot-1".into(),
    operation: Operation::Backup,
    format_tag: "COMMON".into(),
    type_tag: "FULL".into(),
    access: vec![AccessMode::Local],
    capacity_hint: Some(100 * 1024 * 1024 * 1024),
    read_only: false,
    client: Some("10.0.0.12".into()),
    lease_ttl_secs: Some(3600),
})?;

fsm.activate(&lease.lease_id)?;
// ProtectAgent writes through lease.access
fsm.finalize(&lease.lease_id)?;
fsm.release(&lease.lease_id)?;   // keep data
// ... retention expires ...
fsm.destroy_copy(&lease.lease_id)?;
```

## Copy Naming

The manager allocates both `copy_id` and `copy_name`:

```text
COPY_{FORMAT}_{TYPE}_{copy_id}
```

This avoids collisions across concurrent jobs and lets the FSM validate that
paths stay inside its backend root. Agent must use `lease.copy_name` instead of
generating its own copy UUID.

## Persistence and Startup Reconciliation

Use `FsManager::persistent(backend, state_dir)` for durable leases. Each lease is
stored as `state_dir/leases/<lease_id>.json` with atomic replace.

On startup the manager:

1. Loads all lease records.
2. Validates each active/orphaned copy through `StorageBackend::reconcile`.
3. Marks active leases `orphaned` when their copy still exists.
4. Marks leases `failed` when their copy is missing.
5. Calls `StorageBackend::reconcile_runtime`.
   - qcow2: reattach active volumes, unmount/disconnect stale NBD devices,
     rebuild NFS/SMB export state for active repositories;
   - NFS/SMB: ensure the configured export/share exists.
6. Never deletes copy data during reconciliation.

Qcow2 runtime state is persisted under `<fsm-root>/.fsm-runtime/qcow2.json`
with mount/NBD device information, so crash recovery can clean stale resources.

`fptserver --fsm-root <DIR>` defaults the state directory to `<DIR>/.fsm`; use
`--fsm-state-dir <DIR>` to override it.

### qcow2 backend

`Qcow2Backend` allocates **one image per protection**:

```text
<root>/images/<protection>.<format>   # qemu-img create -f qcow2 ...
<root>/mnt/<protection>/              # qemu-nbd -c /dev/nbdN + mount
```

Prepare sequence for a new volume:

1. `qemu-img create -f <format> <image> <size>`
2. allocate a free `/dev/nbdN`
3. `qemu-nbd --connect=/dev/nbdN --format=<format> <image>`
4. `mkfs.xfs -f /dev/nbdN` (or `mkfs.ext4 -F`)
5. `mount -t <fs> -o <opts> /dev/nbdN <mount>`

The volume is reused for all copies of the protection. Copies live under
`<mount>/repos/<protection>/COPY_*`. Access is selected with
`--fsm-image-access`:

| Mode | Returned access |
|---|---|
| `local` | `DataAccess::Local` (co-located agent) |
| `nfs` | `DataAccess::Nfs` for `<mount>/repos` with `sub_path=<protection>` |
| `smb` | `DataAccess::Smb` with share `<base>-<protection>` and `sub_path=<protection>` |

NFS/SMB modes add the volume path to the managed export/share set. On graceful
shutdown (`Ctrl-C`/SIGTERM), the image backend removes its exports/shares,
unmounts volumes, and disconnects qemu-nbd devices.

Requirements: `qemu-img`, `qemu-nbd`, the Linux `nbd` kernel module, `mkfs.*`,
and mount privileges. `--fsm-image-no-manage` treats mount directories as
pre-provisioned (useful for tests or external volume management).

The repository includes a privileged container harness:
`docker/server/Dockerfile` + `docker/server/fsm_smoke.py`. It validates
qcow2 + SMB + qemu-nbd end-to-end. Build release binaries first, then:

```bash
cargo +1.89.0 build --release --features nfs,smb --bin fptserver --bin fpt-agent
docker build -f docker/server/Dockerfile -t fpt-server-test .

# qcow2 + SMB + qemu-nbd, including graceful unmount
docker run --rm --privileged -v /lib/modules:/lib/modules:ro fpt-server-test

# directory + NFSv3 against a host export mounted at /opt/dataset.
# Run as the NFS client uid so the export does not need no_root_squash.
docker run --rm --network host --user 1000:1000 \
  -v /opt/dataset:/opt/dataset \
  --entrypoint python3 fpt-server-test /opt/fpt/nfs_smoke.py

# Real kernel NFS export management (exportfs) smoke test.
docker run --rm --privileged -v /lib/modules:/lib/modules:ro \
  --entrypoint /opt/fpt/nfs_export_smoke.sh fpt-server-test

# qcow2 crash recovery: SIGKILL, restart, verify mount/NBD cleanup.
docker run --rm --privileged -v /lib/modules:/lib/modules:ro \
  -v $PWD/target/debug/fptserver:/opt/fpt/fptserver:ro \
  -v $PWD/target/debug/fpt-agent:/opt/fpt/fpt-agent:ro \
  -v $PWD/docker/server/fsm_crash_smoke.py:/opt/fpt/fsm_crash_smoke.py:ro \
  fpt-server-test python3 /opt/fpt/fsm_crash_smoke.py

# Crash while a task is running: restart marks the lease orphaned and detaches
# stale runtime resources.
docker run --rm --privileged -v /lib/modules:/lib/modules:ro \
  -v $PWD/target/debug/fptserver:/opt/fpt/fptserver:ro \
  -v $PWD/target/debug/fpt-agent:/opt/fpt/fpt-agent:ro \
  -v $PWD/docker/server/fsm_crash_running_smoke.py:/opt/fpt/fsm_crash_running_smoke.py:ro \
  fpt-server-test python3 /opt/fpt/fsm_crash_running_smoke.py
```

## Repository Lifecycle

- `detach_repo(repo_id)` — removes runtime resources (mount/export/share/NBD)
  but keeps copies and leases. Active leases are rejected.
- `destroy_repo(repo_id)` — detaches then deletes all copies and lease records.
  Active leases are rejected.
- `prepare` checks `capacity_hint` against backend available bytes and returns
  `InsufficientCapacity` before allocating.
- Admission quota (`quota_bytes`) reserves active job capacity per repository.
- Auto-growth (`min_free_percent`, `grow_step_bytes`, `max_repo_bytes`) grows
  image-backed repositories before a new job when usage reaches the threshold.
  For qcow2, `quota_bytes` is also used as the hard maximum volume size.
- Directory/NFS/SMB can enforce **XFS project hard quotas** with
  `--fsm-project-quota-mount <MOUNTPOINT>` (also `--project-quota-mount` on
  `fpt-fsm`). The mountpoint must be an XFS filesystem with project quota
  enabled, and the FSM service must run with permission to execute
  `xfs_quota`.

Project quotas are applied to the repository path under `<root>/repos/<id>`:

```text
xfs_quota -x -c "project -s -p <repo> <id>" <mountpoint>
xfs_quota -x -c "limit -p bhard=<bytes> bsoft=<bytes> <id>" <mountpoint>
```

This applies to both local directory repositories and NFS/SMB backends whose
underlying FSM directory lives on the same XFS filesystem.
- `grow_repo(repo_id, additional_bytes)` grows an image-backed repo:
  unmount → `qemu-img resize +N` → remount → `xfs_growfs`/`resize2fs`.
  Directory backends return `Unsupported`.

REST:

```text
POST   /fsm/repos/:repo_id/detach
POST   /fsm/repos/:repo_id/grow   {"additional_bytes": 1073741824}
DELETE /fsm/repos/:repo_id
```

## Restore Leases

Restoring an FSM-managed copy creates a separate read-only lease:

1. Locate the retained backup lease by `copy_id`, `copy_name`, or local path.
2. Call `StorageBackend::attach` to mount/re-export the existing copy.
3. Return copy-specific access (`.../<protection>/<copy_name>`).
4. Release the lease after restore; never destroy the shared copy.

Restore leases are marked `operation=restore`, `read_only=true`, carry no
retention deadline, and are skipped by retention GC (released restore leases are
pruned without deleting data).

## Retention and GC

`PrepareRequest.retention_secs` sets `retention_until_unix` at prepare time.
`set_retention` can update it later.

`FsManager::gc(now)` destroys copies that satisfy all conditions:

- state is `released`, `failed`, or `orphaned`;
- `retention_until_unix` is set and `now >= retention_until_unix`.

Copies without a deadline are retained indefinitely; active leases and
in-progress jobs are never touched. `fptserver` runs GC every
`--gc-interval-secs` (default 3600, `0` disables) and exposes
`POST /fsm/gc` for an immediate scan.

## ProtectServer Integration

With `fptserver --fsm-root <DIR>`, the server orchestrates:

```text
create task
  -> FSM prepare (allocate copy, create D/M/C_REPO)
  -> inject target + copy_name into agent request
  -> submit to fpt-agent serve (or spawn worker fallback)
  -> agent activate/scan/backup
  -> FSM finalize + release (data retained)
  -> later retention: destroy_copy
```

If the agent cannot accept/spawn the task, the server aborts and deletes the
copy. If the
agent runs but the backup fails, the lease is released and the copy is retained
for `--resume`.

## Backends

`StorageBackend` is the extension point:

| Backend | Status | Purpose |
|---|---|---|
| `DirBackend` | implemented | Tests, development, server-local repos |
| `NfsExportBackend` | implemented | Directory repo + managed NFSv3 export |
| `SmbShareBackend` | implemented | Directory repo + managed Samba share |
| `Qcow2Backend` | implemented | qcow2/raw image + qemu-nbd + mount |
| raw + loop | planned | Simpler loop-device variant |
| libguestfs | planned/optional | Offline fsck, inspect, repair |

### NFS backend

`NfsExportBackend` wraps `DirBackend` and, on first prepare, writes:

```text
<root> <clients>(rw,sync,no_subtree_check,insecure,root_squash)
```

to `/etc/exports.d/fpt-managed.exports` (configurable), then runs
`exportfs -ra`. Only `<root>/repos` is exported, keeping `.fsm` state out of the
share. It returns:

```text
DataAccess::Nfs { host, export = <root>/repos, sub_path = "<protection>" }
```

The default `insecure` option is required by the userspace NFSv3 client.
Export management needs root; pass `--fsm-nfs-no-manage-exports` when the
export is managed externally.

### SMB backend

`SmbShareBackend` configures a Samba share through:

```text
net conf setparm <share> path <root>
net conf setparm <share> "read only" no
net conf setparm <share> browseable no
net conf setparm <share> "valid users" <user>   # optional
smbcontrol all reload-config
```

It returns:

```text
DataAccess::Smb { host, share, sub_path = "<protection>", username, secret_ref }
```

`secret_ref` is `env:NAME`, `file:PATH`, or a literal value and is resolved by
ProtectServer when building the agent task. Share management needs root; pass
`--fsm-smb-no-manage-share` for externally managed shares.

`DirBackend` creates `D_REPO/`, `M_REPO/meta/`, and
`C_REPO/{ctrl,logs,status}/` under the allocated copy directory. It runs without
root and is the reference lifecycle implementation.

## Safety Rules

- All IDs are validated as a single path component; `..` and separators are
  rejected.
- `destroy` re-checks that the target stays under the backend root.
- Active leases cannot be destroyed.
- `release` is idempotent; `prepare` is idempotent per active job.
- Backends should serialize mount/export operations; the current manager keeps
  prepare/release/destroy operations under a process-wide lock.
