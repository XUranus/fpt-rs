---
slug: /
sidebar_position: 1
title: Fpt Backup Engine Documentation
---

# Fpt Backup Engine

Welcome to the **Fpt** documentation. Fpt is a high-performance, cross-platform file backup and recovery system written in Rust.

## Quick Links

- **[Getting Started](./guides/quick-start)** — Build and run your first backup
- **[Architecture Overview](./architecture/overview)** — How Fpt works under the hood
- **[CLI Reference](./reference/fptcli)** — Complete command reference
- **[Transport Engines](./transports/overview)** — Local, NFS, and SMB transports
- **[Content Verification](./concepts/verification)** — `--verify` semantics
- **[Remote Restore & Staging](./concepts/remote-restore)** — on-demand restore
- **[Durability & Resume](./concepts/durability-and-resume)** — `--sync`/`--resume`
- **[On-Disk Format v2](./concepts/format-versioning)** — Meta/XMeta/cache layout
- **[Troubleshooting](./guides/troubleshooting)** — common failures

## Key Features

- **Multi-transport**: Local filesystem, NFS, and SMB as source, target, and restore copy source
- **Two incremental models**: permanent incremental snapshots and aggregated copy chains
- **Aggregate backup**: Packs small files into blobs + indexes; on-demand remote restore
- **Content verification**: SHA-256 `--verify` for backups and restores
- **Durability & resume**: `--sync`, status sentinels, `--resume`
- **Hardlink/symlink/special-file handling**: local fidelity; documented remote degradation
- **Format v2**: fixed Meta records + XMeta, sorted dcache, streaming diff
- **Cross-platform**: Linux and Windows support (SMB feature requires rustc >= 1.89)
