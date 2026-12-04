---
title: On-Disk Format (Version 2)
description: Meta/Cache headers, fixed-size Meta records, XMeta, aggregate indexes, and compatibility rules.
---

# On-Disk Format (Version 2)

`FORMAT_VERSION` is currently **2**. Version 2 is the only supported format;
older copies must be rebuilt.

## File Headers

Meta and cache files start with a 16-byte header:

```text
[magic: 8][version: u32 LE][header_size: u32 LE]
```

| File | Magic |
|---|---|
| Meta | `FPTMETA\0` |
| Cache | `FPTCACH\0` |

Readers validate magic and version; locators for Meta records are absolute file
offsets.

## Meta Files

Metadata is stored as TLV records:

```text
[tag: u8][length: u32 LE][payload]
```

| Tag | Record |
|---|---|
| 1 | legacy full DirMeta (read-only compatibility in code) |
| 2 | legacy full FileMeta (read-only compatibility in code) |
| 3 | XMeta (variable-length metadata) |
| 4 | fixed-size FileMeta |
| 5 | fixed-size DirMeta |

Version 2 writers emit tags 4/5 + 3. Fixed records are hand-written, not bincode:

### FixedFileMeta (76 bytes)

```text
id u64
mode u32, uid u32, gid u32, attr u32
atime u32, ctime u32, mtime u32
devno u64, size u64, rdev u64, links u64
xmeta_fid u32, xmeta_offset u32
```

`xmeta_fid == u32::MAX` means “no XMeta”.

### FixedDirMeta (52 bytes)

```text
id u64
mode u32, uid u32, gid u32, attr u32
atime u32, ctime u32, mtime u32
devno u64
xmeta_fid u32, xmeta_offset u32
```

### XMeta

Holds variable-length data: name, path, security descriptor, POSIX ACLs,
symlink target, xattributes, sparse ranges.

`MetaRepoReader::get_fmeta/get_dmeta` rehydrates fixed records from XMeta
transparently.

## Cache Files

`fcache_*.dat` and `dcache_*.dat` use the same 16-byte header and fixed-size
entries (20 / 32 bytes). dcache shards are written sorted by inode.

- New scans sort dcache per writer shard, spilling chunks and k-way merging them
  (`FPT_DCACHE_SORT_CHUNK` controls chunk size).
- Incremental diff k-way merges sorted shards; legacy unsorted shards fall back
  to in-memory sorting.
- File/dir diff hashes exclude `atime` to avoid spurious recopies.

## Aggregate Indexes

| Layout | Index | Blobs |
|---|---|---|
| `shard` | `D_REPO/.AGGR/AGGREGATE_INDEX.bidx` | `D_REPO/.AGGR/shard-*/` |
| `dir-level` | `<dir>/.AGGR_DIR/AGGREGATE_IDX.sqlite` | `<dir>/.AGGR_DIR/` |

## Compatibility Rules

- Version 2 does not read version 1 Meta/Cache payloads.
- `MetaCommon` includes uid/gid; `FileMeta` includes `rdev`; sparse ranges live
  in XMeta.
- Resume/verification require copies produced by a version-2 binary.
