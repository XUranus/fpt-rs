---
title: Permanent Incremental & Aggregated Chains
description: How common snapshot copies use permanent incremental backups, and how aggregated incremental copies form a restore chain.
---

# Permanent Incremental & Aggregated Chains

Fpt supports two fundamentally different incremental models. They are not
interchangeable: the copy format decides which model applies.

| Copy format | Incremental model | New copy contents | Restore |
|---|---|---|---|
| `common` (snapshot) | **Permanent incremental** | Cloned base + applied delta = synthetic full snapshot | Direct, single copy |
| `aggregated` | **Incremental chain** | Only the delta (changed/new files) | Replay the chain |

## Common / Snapshot Copies: Permanent Incremental

A common copy is a mountable snapshot: it contains ordinary files, metadata,
symlinks, hardlinks, and special files (on local targets).

```bash
# First copy: full snapshot
fptcli backup -d /data -t /backup --format common

# Later: permanent incremental
fptcli backup -d /data -t /backup \
  --format common \
  --incremental-base /backup/COPY_COMMON_FULL_<uuid> \
  --hardlink --mtime
```

What happens:

1. The scanner performs a full scan and diffs it against the base copy's Meta.
2. The new copy directory is **cloned from the base copy's `D_REPO`** using
   `repoclone` (reflink when supported, byte-copy fallback).
3. Copy / Delete / Hardlink / Mtime phases are applied to the clone.
4. The new `M_REPO`/`C_REPO` describe the current full filesystem.
5. The result is a **synthetic full snapshot** that can be mounted or restored
   directly. `base_copy` is recorded for audit only.

The CLI automatically enables delete/hardlink/mtime for a permanent incremental
backup. `--verify` is supported because the resulting copy is complete.

### `repoclone`

`repoclone` is a small binary crate used by permanent incremental backups:

```bash
repoclone <SOURCE_DIR> <DEST_DIR> [reflink|copy|hardlink]
```

- `reflink` (default): Linux `FICLONE`, falling back to copy.
- `copy`: plain byte copy.
- `hardlink`: hardlink baseline (callers must break links before modifying).

It preserves directories, files, symlinks, permissions, and timestamps.

## Aggregated Copies: Incremental Chains

Aggregated copies pack small files into blob files and are intended for restore
only. An incremental aggregated backup creates a **new copy containing only the
delta**:

```bash
fptcli backup -d /data -t /backup --format aggregated \
  --incremental-base /backup/COPY_AGGR_FULL_<uuid>
```

The manifest records:

- `chain`: ordered copy UUIDs, oldest → current;
- `chain_copies`: matching copy directory names (e.g.
  `COPY_AGGR_FULL_<uuid>`), used to locate remote ancestors;
- `base_copy`: the immediate base copy.

### Restoring a chain

Aggregated restores resolve data across the chain:

- the newest copy's full Meta supplies the final file list;
- aggregate indexes and blobs are looked up newest → oldest;
- files deleted before the newest scan are absent from its Meta and therefore
  not restored.

For remote copies, Fpt stages only metadata and aggregate indexes
(`DownloadScope::MetadataAndIndexes`) and reads blob slices on demand. Chain
ancestors are staged into a temporary `CHAIN_<uuid>/COPY_*` layout and cleaned
up after a successful restore.

## Choosing a Model

| Requirement | Use |
|---|---|
| Mountable snapshot, full metadata, hardlinks, special files | `common` + permanent incremental |
| Space-efficient small-file storage, restore-only | `aggregated` + incremental chain |
| Simple single-copy restore | `common` full / synthetic full |
| Minimal transfer for changed small files | `aggregated` incremental |

## Limitations

- Permanent incremental currently requires a local target (repoclone is local).
- Aggregated incremental copies cannot be mounted.
- `--verify` rejects aggregated incremental backups because their stored
  controls describe a delta; restore-time verification supports chains.
- Old copies created before `chain_copies` was introduced cannot be used for
  remote chain staging without rebuilding.
