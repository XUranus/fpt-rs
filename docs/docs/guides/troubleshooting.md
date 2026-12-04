---
title: Troubleshooting
description: Common failures and their causes across NFS, SMB, restore, verification, and resume.
---

# Troubleshooting

## NFS restore hangs with many subtasks

**Symptom:** restore with `--jobs > 1` stalls; `--jobs 1` works.

**Cause:** each subtask created its own NFS connection pool of
`--nfs-connections` size, multiplying connection count.

**Fix:** current builds scale per-subtask NFS connections by `jobs × chain
length`. If you still hit limits, lower `--nfs-connections` or `--jobs`.

## SMB restore reports `Object Name Not Found`

For aggregated copies, ensure the copy's `D_REPO/.AGGR/AGGREGATE_INDEX.bidx`
exists. Older builds skipped hidden `.AGGR` during remote staging; current
builds force hidden traversal. Re-run the restore with a current binary or
perform full staging.

## `ln -s` fails on a CIFS mount

A CIFS mount may not support POSIX symlink creation even with `symlink=native`.
Use Fpt's SMB URL restore (`-t smb://...`) so symlinks are created as SMB
reparse points, rather than restoring to a local mount path.

## Special file backup/restore fails on NFS/SMB

NFSv3 and SMB cannot recreate FIFO/socket/device nodes. Common-format operations
record these as failures instead of silently dropping them. Use a local target
for complete special-file fidelity, or exclude such files for remote targets.

## ACL/xattr errors on CIFS/NFS

Unsupported ACL/xattr operations are downgraded to debug logs. If you need
explicit failure, check `fsdiff --compare-acl/--compare-xattrs` after restore.

## `--resume` refuses to start

Resume requires `C_REPO/status/SCAN_<uuid>.DONE`. If the scan was interrupted,
start a new backup rather than resuming. Resume also assumes the source did not
change during the interruption.

## `unsupported file format version`

The copy was created by a different `FORMAT_VERSION`. Version 2 does not read
older Meta/Cache payloads. Rebuild the copy with a current binary.

## Staging directories left behind

Successful restores/backups clean staging; failed jobs keep it for diagnosis.
`FPT_KEEP_TEMP=1` keeps staging even on success.

## Remote backup `--verify` fails

`backup --verify` supports local source + remote target by staging the remote
copy after post-job. Remote sources are not supported; verify from the source
host or use `fsdiff`.
