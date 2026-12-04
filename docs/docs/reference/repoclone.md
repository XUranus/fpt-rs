---
title: repoclone
description: Clone helper used by permanent incremental backups.
---

# repoclone

`repoclone` is a small binary crate (`crates/repoclone`) used by permanent
incremental common-format backups to clone the base snapshot's `D_REPO`.

## Usage

```bash
repoclone <SOURCE_DIR> <DEST_DIR> [reflink|copy|hardlink]
```

Default mode: `reflink`.

| Mode | Behavior |
|---|---|
| `reflink` | Try Linux `FICLONE`; fall back to byte copy |
| `copy` | Byte copy |
| `hardlink` | Create hardlinks to source files |

## What Is Preserved

- directory tree;
- regular file contents;
- symlinks;
- permission bits;
- access/modification timestamps.

## Notes

- `hardlink` mode is for cheap baselines; callers must break links before
  modifying files, otherwise the base copy is modified too.
- Reflink support depends on the source/destination filesystem.
- The crate exposes both a library (`clone_tree`) and the `repoclone` binary.
