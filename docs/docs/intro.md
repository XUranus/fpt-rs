---
sidebar_position: 1
title: Welcome to Fpt
slug: /
---

# Welcome to Fpt

**Fpt** (File Protection Tool) is a high-performance backup and restore engine written in Rust. It is designed for fast, reliable data protection across local filesystems, NFS exports, and SMB/CIFS shares.

Whether you are backing up a few gigabytes of documents or millions of small files on a remote NAS, fpt-rs gives you a single command-line interface to scan, copy, verify, and restore your data with confidence.

## Key Features

- **Multi-transport support** -- back up and restore from local disk, NFS v3 exports, and SMB/CIFS shares using a unified URL-based interface.
- **Aggregate backup** -- packs many small files into large blob files, dramatically reducing metadata overhead and improving throughput on HDDs and remote shares.
- **Two incremental models** -- permanent incremental for mountable `common` snapshot copies, and incremental chains for restore-only `aggregated` copies.
- **Hardlink preservation** -- detects and recreates hardlinked files at the target, preserving storage efficiency.
- **Phase-oriented pipeline** -- copy → delete → hardlink → mtime, scheduled per control file; aggregated backups run only the copy phase.
- **On-demand remote restore** -- remote common/aggregated copies stage only metadata and aggregate indexes; file data and blob slices are read on demand.
- **Content verification** -- `--verify` performs SHA-256 checks after backups and restores, including aggregated chain restore verification.
- **Durability & resume** -- optional `--sync` fsyncs data and manifest; `--resume` skips completed phase subtasks using status sentinels.
- **Format version 2** -- fixed-size Meta records + XMeta, cache headers, sorted/external-sorted dcache, and streaming incremental diff.
- **Structured failure logs** -- every failed file is recorded in CSV, JSON, or XML format with error classification, making post-backup triage straightforward.
- **Configurable retry with backoff** -- transient I/O errors (network timeouts, NFS jukebox errors) are retried with exponential backoff and jitter.
- **Parallel I/O** -- worker thread pools and async task queues saturate available bandwidth on both local and remote endpoints.

## Architecture at a Glance

```mermaid
flowchart TD
    subgraph CLI["CLI Tools"]
        fptcli["fptcli"]
        fsscan["fsscan"]
        fsbackup["fsbackup"]
        fsdiff["fsdiff"]
        metainspect["metainspect"]
    end

    subgraph Scanner["Scanner Layer"]
        scan_engine["Scan Engine"]
        metadata["Metadata Storage"]
        control_files["Control Files"]
    end

    subgraph Backup["Backup Layer"]
        copy["Copy Phase"]
        hardlink["Hardlink Phase"]
        delete["Delete Phase"]
        mtime["Mtime Phase"]
        aggregate["Aggregate Engine"]
    end

    subgraph Transport["Transport Layer"]
        local["Local FS"]
        nfs["NFS v3"]
        smb["SMB/CIFS"]
    end

    fptcli --> scan_engine
    fsscan --> scan_engine
    scan_engine --> metadata
    scan_engine --> control_files
    fptcli --> copy
    fsbackup --> copy
    copy --> hardlink --> delete --> mtime
    copy --> aggregate
    copy --> local
    copy --> nfs
    copy --> smb
```

## CLI Tools

| Tool | Purpose |
|---|---|
| `fptcli` | Unified backup and restore orchestrator -- the primary entry point |
| `fsscan` | Standalone filesystem scanner that produces metadata and control files |
| `fsbackup` | Low-level backup executor that runs a single subtask from a control file |
| `fsdiff` | Directory comparison tool that reports differences between source and target |
| `metainspect` | Metadata inspector -- reads metadata, cache, and control files in JSON/CSV/TSV |

## Where to Go Next

- **[Quick Start](./guides/quick-start.md)** -- install, build, and run your first backup in five minutes.
- **[Installation](./guides/installation.md)** -- build requirements, feature flags, and platform notes.
- **[First Backup Walkthrough](./guides/first-backup.md)** -- a detailed step-by-step guide with example data.
- **[NFS Setup](./guides/nfs-setup.md)** -- configure NFS mounts and back up remote exports.
- **[SMB Setup](./guides/smb-setup.md)** -- configure SMB shares and back up Windows/NAS targets.
- **[Permanent Incremental & Chains](./concepts/permanent-incremental.md)** -- the two incremental models and `repoclone`.
- **[Content Verification](./concepts/verification.md)** -- `--verify` semantics and supported shapes.
- **[Remote Restore & Staging](./concepts/remote-restore.md)** -- on-demand data reads, symlinks, and special files.
- **[Durability & Resume](./concepts/durability-and-resume.md)** -- `--sync`, status sentinels, and `--resume`.
- **[On-Disk Format v2](./concepts/format-versioning.md)** -- Meta/XMeta/cache layout and compatibility.
- **[Performance Tuning](./guides/performance-tuning.md)** -- workers, buffers, blob sizes, and memory planning.
- **[Logging](./guides/logging.md)** -- log routing, verbosity levels, and the `--log-file` flag.
- **[Failure Handling](./guides/failure-handling.md)** -- structured failure logs and retry policy options.
- **[Troubleshooting](./guides/troubleshooting.md)** -- common NFS/SMB/restore/verify problems.
