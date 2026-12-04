---
title: Remote Restore & Staging
description: How NFS/SMB copies are staged, when data is read on demand, and how remote symlinks, special files, and metadata are handled.
---

# Remote Restore & Staging

Restore consumes a copy layout (`manifest.json`, `D_REPO`, `M_REPO`, `C_REPO`).
When the copy lives on NFS or SMB, Fpt stages part or all of it locally.

## Staging Modes

| Copy shape | Staging |
|---|---|
| Local copy | none |
| Remote common full copy | metadata only (manifest/M_REPO/C_REPO); data read on demand |
| Remote aggregated full copy | metadata + aggregate indexes; blob slices read on demand |
| Remote aggregated incremental chain | metadata + indexes for every chain copy |
| `--verify` | full copy staging (verification needs local data) |

`DownloadScope`:

- `Full` — everything;
- `MetadataOnly` — manifest/M_REPO/C_REPO;
- `MetadataAndIndexes` — metadata + `AGGREGATE_INDEX.bidx` /
  `AGGREGATE_IDX.sqlite`, no blobs.

Downloads enable hidden traversal so `.AGGR` / `.AGGR_DIR` indexes are included.

## On-Demand Data Sources

`RestoreSource` has three forms:

- `Local` — local staged `D_REPO`;
- `Remote` — local indexes + remote file/blob reads;
- `Chain` — newest-to-oldest remote sources for aggregated chains.

Remote data reads use the same transport clients as backup:

- NFS `READ3` via `NfsRestoreSource`;
- SMB `READ` via `SmbRestoreSource`.

Blob slices are read using a synthetic metadata size so NFS reads only the
requested slice. Chain fallback preserves the original relative path to avoid
duplicated `D_REPO/D_REPO` prefixes.

## Remote Symlinks

- **NFS target**: created with `SYMLINK3`.
- **SMB target**: created as an `IO_REPARSE_TAG_SYMLINK` reparse point.
  - relative targets use `SYMLINK_FLAG_RELATIVE`;
  - Windows absolute targets get a `\??\` SubstituteName prefix;
  - Linux SMB servers have been validated; Windows server behavior depends on
    server configuration.

## Special Files

NFSv3 and SMB cannot recreate FIFO/socket/device nodes.

- Common-format backup to a remote target records the special file in the
  failure log and fails the subtask.
- Aggregated copies skip special files by design.
- Restore to a remote target fails the special file explicitly.
- Restore to a local target recreates nodes with `mknod`.

## ACL / xattr Downgrade

When a target filesystem does not support ACLs or xattrs:

- unsupported errors (`ENOTSUP`, `operation not permitted`) are logged at debug;
- other errors are logged as warnings;
- symlinks skip xattr/ACL restoration entirely.

## Chain Cleanup

Ancestors are staged under `temp_base/CHAIN_<uuid>/COPY_*`. After a successful
restore the chain staging and `RESTORE_PLAN_*` directories are removed.
`FPT_KEEP_TEMP=1` retains them for debugging.
