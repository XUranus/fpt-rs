---
title: Durability, Status Sentinels & Resume
description: fsync semantics, crash-recovery status files, --resume behavior, and temporary staging cleanup.
---

# Durability, Status Sentinels & Resume

## Durability (`--sync`)

By default Fpt relies on OS page-cache flushing. `--sync` enables explicit
durability:

- local copy: `flush()` + `sync_data()` for every copied file;
- local restore: `sync_all()` after each restored file;
- `manifest.json`: `sync_all()` after writing.

```bash
fptcli backup -d /data -t /backup --sync
fptcli restore -c /backup/COPY_... -t /restore --sync
```

Remote-target durability depends on the NFS/SMB server semantics; `--sync` only
covers local writes.

## Status Sentinels

Backups write status files under `C_REPO/status/`:

| File | Meaning |
|---|---|
| `SCAN_<uuid>.RUNNING` | scan in progress |
| `SCAN_<uuid>.DONE` | scan completed |
| `SUBTASK_<id>.RUNNING` | subtask running |
| `SUBTASK_<id>.DONE` | subtask succeeded |
| `SUBTASK_<id>.FAILED` | subtask failed |
| `CTRL_<phase>_<control>.DONE` | a specific phase/control pair completed |

`CTRL_*` files are the resume keys; `SUBTASK_*` files are per-run diagnostics.

## `--resume`

```bash
fptcli backup -d /data -t /backup --resume /backup/COPY_COMMON_FULL_<uuid>
```

Resume behavior:

1. Reuse the existing copy directory instead of creating a new one.
2. Require `SCAN_<uuid>.DONE`; otherwise fail with a clear error.
3. Skip phase/control subtasks whose `CTRL_<phase>_<control>.DONE` exists.
4. Re-run everything else.

Intended use: recovering a backup interrupted during copy or post-copy phases.
Resume assumes the source did not change during the interruption; it does not
validate source stability.

## Temporary Staging & Cleanup

Remote operations use local staging:

- backup to remote target: `temp_base/COPY_*` (M_REPO/C_REPO/manifest);
- restore from remote copy: `temp_base/RESTORE_*` or `temp_base/CHAIN_*`;
- restore plan: `temp_base/RESTORE_PLAN_*`.

Successful restores remove their staging and plan directories. Successful
remote-target backups remove the local copy staging. Failed operations keep
staging for diagnosis. Set `FPT_KEEP_TEMP=1` to retain staging after success.

## Error Propagation

- Scan failures (`failed_files`/`failed_dirs`) fail the backup.
- Control/meta open failures are preflighted and fail the subtask.
- Producer/task panics in AIO pipelines increment `files_failed`.
- Special files on remote targets are recorded as failures instead of being
  silently dropped.
