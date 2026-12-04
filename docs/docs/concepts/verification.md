---
title: Content Verification
description: SHA-256 verification for backups and restores, supported targets, chain verification, and limitations.
---

# Content Verification

`--verify` re-reads data and compares SHA-256 digests. It is a post-operation
integrity check, not an online checksum stored in metadata.

## Backup Verification

```bash
fptcli backup -d /data -t /backup --verify
```

| Source | Target | Supported |
|---|---|---|
| local | local | yes |
| local | NFS/SMB | yes — the remote copy is staged locally after post-job, verified, then removed |
| remote | any | no |

Supported copy shapes:

- common full copy;
- common permanent incremental (synthetic full);
- aggregated full copy (small files are read back from their blobs).

Rejected:

- aggregated incremental copies (their stored controls only describe a delta);
- remote sources.

## Restore Verification

```bash
fptcli restore -c /backup/COPY_... -t /restore --verify
```

- Requires a **local restore target**.
- Builds a full verification plan from the newest copy's complete Meta.
- Supports common full/synthetic copies, aggregated full copies, and aggregated
  incremental chains.
- For chains, expected data is resolved newest → oldest across the chain.
- Remote copy sources are supported because they are staged locally first.

## How It Works

1. Walk the relevant copy control files (or generate a full plan from Meta for
   chains).
2. Compute the source-side digest:
   - local files for backup verification;
   - copy/blob data for restore verification.
3. Compute the target-side digest.
4. Compare; mismatches fail the task and are listed in the error message.

`--verify` roughly doubles read I/O for the verified data. Use it for critical
backups rather than every run.

## Relationship to `fsdiff`

`fsdiff` is an independent comparison tool that can check two trees at any time,
including ACL/xattr/mtime comparisons. `--verify` is integrated into the backup
or restore job and uses the copy's metadata/control files to decide what to
check.
