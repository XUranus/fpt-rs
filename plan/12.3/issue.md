# fpt-rs 问题清单与优化计划（12.3）

> 范围：对 `src/` 全链路源码与 `docs/docs/` 文档的深度阅读，并对关键行为做了本机 release 构建验证。
> 目标：记录当前设计/实现缺陷、未实现的备份/恢复场景，并给出分级修复计划与验收标准。

---

## 0. 结论摘要

项目整体架构（4 层 + 对称传输引擎）清晰，但当前更接近“可跑通主路径的原型”，**备份/恢复的数据保真度和增量能力存在多处硬缺口**。按严重程度：

| 级别 | 问题 | 影响 |
|---|---|---|
| P0 | 增量副本无法单独恢复（不读 `base_copy` 链） | 增量备份实质不可恢复 |
| P0 | `fptcli backup --hardlink` 完全不生效 | 硬链接从未被备份 |
| P0 | 恢复 `--policy` / `--hardlinks` / `--mtime` / `--workers` 全部未接线 | CLI 承诺失效 |
| P0 | NFS/SMB 作为“恢复源”显式未实现 | 远程副本无法恢复 |
| P0 | Local→SMB 备份未设置 `target_prefix` | 数据写到共享根目录而非 `COPY_*/D_REPO` |
| P1 | 远程目标备份直接丢弃 symlink，且不恢复文件元数据 | 远端备份不完整 |
| P1 | 远程目标恢复把 symlink/元数据错误地写到本地相对路径 | 目标错误、污染 CWD |
| P1 | 文件 mtime、uid/gid、目录权限未保存/恢复 | 备份不保真 |
| P1 | 隐藏文件在 fptcli 中永远被排除且无开关 | `.ssh/.config` 等无法备份 |
| P1 | 聚合增量强制关闭 delete/hardlink/mtime | 删除永远不生效 |
| P2 | 多 shard 时阶段重复执行、聚合索引互相覆盖 | 数据竞争/索引丢失 |
| P2 | 错误吞噬、panic 可导致完成判定挂死 | 可靠性 |
| P2 | 无校验/去重/压缩/加密/断点续传/保留策略 | 企业级能力缺失 |

---

## 1. 实测确认的问题

使用 release 构建做最小验证：

1. **增量恢复失败**：full(AGGR) → 修改 → INC(AGGR) → 恢复 INC，未变更文件全部报 `No such file or directory`，恢复结果只有新增/修改文件。
2. **`--policy skip` 无效**：目标已有旧文件，恢复后仍被覆盖。
3. **隐藏文件丢失**：源含 `.config/key`，备份+恢复后只有 `visible`。
4. **`--hardlink` 无效**：源 `a`、`b` 硬链接，`fptcli backup --hardlink` 后 `D_REPO` 中两个文件 inode 不同、链接数为 1，且 C_REPO 无 hardlink 控制文件。
5. **文件 mtime 丢失**：备份的 `D_REPO` 与恢复结果 mtime 都是当前时间；`--mtime` 只恢复目录时间。
6. **目录权限丢失**：源目录 `700`，恢复后 `755`；文件权限只是因为无条件捕获 ACL 才“碰巧”被 `setfacl` 恢复。

---

## 2. 设计层缺陷

### 2.1 “增量 = 独立新副本”与基线链矛盾

- `manifest.base_copy` 只写不读：`src/frame/postjob.rs:103` 记录，`src/frame/restore_job.rs:172-210` 完全未使用。
- 增量扫描只把变更条目写进 copy control，但 `M_REPO` 仍是全量扫描元数据，于是恢复计划会包含**全部文件**，而增量副本 `D_REPO` 只含变更文件 → 未变更文件必然恢复失败（已实测）。
- 设计上缺少：base 链解析、逐层回退读取、增量索引合并、恢复时的 `copy → base → base...` 顺序。
- 结论：当前增量只能用于“在已有全量副本上原地应用增量”（legacy `fsbackup` 测试方式），`fptcli backup --incremental-base` 产生的新 COPY 目录**不可独立恢复**。

### 2.2 聚合与增量/阶段语义冲突

- `fptcli` 强制“增量只能用 aggregated”（`src/bin/fptcli.rs:454-456`）。
- 同时 aggregated 又强制关闭 hardlink/delete/mtime（`src/bin/fptcli.rs:508-510`）。
- 结果：增量必须用聚合，而聚合一定不执行 delete → `diff` 生成的 `delete_*.control.bin` 永远不生效。删除的文件会永远留在基线/后续副本中。
- 聚合的 `hardlink/mtime` 同样被禁用，所以聚合备份天然丢失硬链接和时间戳。

### 2.3 “元数据/控制文件永远本地”的设计没有闭环

- 远端目标时 M_REPO/C_REPO 本地 staging 后上传，但 staging 目录从不清理（`src/frame/backup_job.rs:162-174`、`postjob.rs:149-263`）。
- 远端恢复 staging（`src/frame/restore_job.rs:128-145`）与恢复计划目录 `RESTORE_PLAN_*`（`restore_job.rs:191-195`）也从不清理。
- 崩溃恢复只有“写状态文件”，没有任何读取/续跑逻辑：`SUBTASK_*.RUNNING/DONE/FAILED` 写在 `backup_job.rs:362,393-415`，`RepoLayout::has_status`（`repo.rs:132`）无人调用；`SCAN_*` 状态根本没有创建。文档宣称的 crash recovery 未实现。

### 2.4 控制文件后处理破坏“可扩展/流式”设计

- `normalize_control_artifacts` 在扫描结束后把每个 control 文件**整体读入 Vec 再重写**（`src/scanner.rs:58-100` 及后续函数）。
- 这与 spill queue、100B+ 文件的设计目标冲突：控制文件本身可能数十 GB，后处理需要同等量级内存。
- 且是“写临时文件再 rename”，崩溃时控制文件可能停在物理路径未归一化状态。

### 2.5 认证/完整性/生命周期能力缺失

- 无块级或文件级校验和存储，备份后不校验；只有独立 `fsdiff` 工具事后比对。
- 无加密、压缩、去重、快照保留/过期（GC）、配额预检。
- 无 `fsync`/`sync_all`，`File::flush` 只到 OS page cache，掉电后 manifest 成功但数据可能丢失。

### 2.6 元数据格式无版本化

- `MetaCommon` 直接 bincode 落盘（`src/scanner/metadata/filemeta.rs`），`meta_*.dat` 只有 `[tag][len][bincode]`，没有 magic/version/endianness 标记（`meta_storage.rs`）。
- 结构体字段调整后旧副本不可读，跨版本兼容性为零。
- 时间戳统一 `u32` 秒（`filemeta.rs:30-38`）：无亚秒精度，2106 年溢出。

---

## 3. 实现层缺陷（按模块）

### 3.1 CLI 参数未接线

| CLI 参数 | 实际情况 | 证据 |
|---|---|---|
| backup `--jobs` | `BackupJobConfig.max_concurrent_subtasks` 从未被读取，subtask 无上限全量 spawn | `src/frame/backup_job.rs:89,313-374` |
| backup `--workers` | 只用于扫描线程；`BackupConfig` 根本没有 worker 字段，复制固定默认 8 | `src/frame/subtask.rs:134-147`；`backup.rs:165` |
| restore `--workers` | `RestoreConfig` 无 worker 字段，恢复固定默认 8 | `src/frame/subtask.rs:247-255`；`restore_impls.rs:26-64` |
| restore `--policy` | `RestoreJobConfig.policy` 未传入 `RestoreConfig`，后者默认 `Replace` | `restore_job.rs:43,247-255`；`restore_impls.rs:61` |
| restore `--hardlinks` | 在 CLI 直接解构成 `_hardlinks` 丢弃 | `src/bin/fptcli.rs:818-822` |
| restore `--mtime` | 同上丢弃；且 mtime 阶段只处理目录 | `fptcli.rs:818-822`；`control_plan.rs:191-200` |

### 3.2 硬链接

- fptcli 的 `ScanConfig` 没有 `scan_hardlinks` 字段（`src/frame/scan.rs:96-116`），扫描时 `hardlink_index` 永远不创建（`src/native.rs:124-125`），因此不会生成 `hardlink_*.control.bin`。
- `--hardlink` 只设置了备份阶段开关（`fptcli.rs:508`），没有控制文件可读，阶段空转。
- 增量 diff 只生成 copy/delete，完全不生成 hardlink 控制文件（`src/scanner/metadata/diff.rs:139-256,494-508`）。
- 因此：**全量/增量的 fptcli 备份都丢硬链接**；legacy `fsscan --scan-hardlinks` 是唯一可用路径。
- 恢复端即使有 hardlink 控制文件，也因 `restore_hardlinks=false` 被跳过（`backup.rs:721-725`）。

### 3.3 隐藏文件与扫描选项

- `scan_hidden` 默认 `false`（`options.rs:224`），本地扫描在 `native/scanner.rs:356-360` 直接跳过。
- fptcli 的 `ScanFilterArgs` 只暴露 4 类路径模式，没有 hidden/ACL/xattr/follow-symlink/skip 选项（`fptcli.rs:239-255`）。
- 结果：所有 `fptcli` 备份静默丢失点文件/点目录。
- `scan_acl`、`scan_xattrs` 两个 flag 在 fstat 中**完全未被使用**：Linux 上无条件读取 xattr 与 ACL（`src/native/fstat.rs:54-75`）。所以：选项无效，且本地扫描恒有额外开销；NFS/SMB 扫描则恒为 `None`（`src/nfs/fstat.rs:33-36`、`src/smb/fstat.rs:41-44`）。

### 3.4 元数据保真

- `MetaCommon` 没有 `uid/gid` 字段（`filemeta.rs:28-62`）；mtime 控制文件里 `uid/gid` 硬编码为 0（`scanner/engine.rs:316-317`）。
- 本地复制只调用 `restore_common_metadata`，Unix 下只设置 xattr/ACL，不设置 mode、owner、文件 mtime（`native/backup/local_metadata.rs:8-16`）。
- 本地的“文件权限保留”实际上是 `setfacl` 的副作用；目录不调用该函数，所以目录权限丢失。
- 文件 mtime 从未写入 mtime 控制文件；`mtime` 阶段也只 `utimensat` 目录（`control_plan.rs:191-200`；`native/backup/mtime.rs:163-190`）。
- 远端（NFS/SMB）备份的 AIO 执行器只写数据，不调用任何元数据恢复（`backup/aio/executor.rs:34-116`）；NFS/SMB 的 mtime 阶段也只设置时间，不设置 mode/uid/gid（`nfs/backup/mtime.rs:86-88`）。
- 稀疏文件：本地 `copy_stream` 顺序读写，不会打洞（`native/backup/local_block.rs:6-19`）；检测算法只给出“末尾一个洞”的近似（`fstat.rs:295-317`）；只有 Windows 目标会 `mark_sparse`（`aio/local_fs.rs:43-50`）。

### 3.5 特殊文件

- 扫描器把 FIFO/socket/char device 也作为 `FileMeta` 放进控制文件（`native/scanner.rs:204-232`），默认只跳过 block device。
- 复制阶段对它们走 `File::open` + 读（`local_executor.rs:216-291`）。FIFO 的阻塞打开会导致**备份线程永久挂起**，socket 则直接失败。
- 没有 mknod 语义，也没有“跳过特殊文件”的通用策略。

### 3.6 远程备份链路

- AIO 文件执行器对 symlink 直接 `return`（`backup/aio/executor.rs:35-38`），不建链接、不计数、不报错 → NFS/SMB 备份静默丢 symlink。
- `Local→SMB` 的 `SmbFileBackup` 没有设置 `target_prefix`（`frame/backup_impls.rs:484-501`），而 orchestrator 默认取空串（`backup.rs:332`）。于是数据/聚合 blob/索引写到共享根，而 M_REPO/C_REPO/manifest 写在 `COPY_*/` 下，目录结构自相矛盾。
- `Local→NFS`、`NFS→NFS` 等其它方向都显式设置了 `target_prefix`，唯独该方向遗漏，像是回归。

### 3.7 远程恢复链路

- NFS/SMB 作为恢复源：prereq 直接 `Unsupported`（`frame/prereq.rs:196-198,216-218`），后续 staging 根本没实现。
- 恢复目标为 NFS/SMB 时，恢复管线仍传入 `LocalRestoreOps`（`backup.rs:790,823`）：
  - symlink 会在**本地 CWD 的相对路径**创建（`restore_pipeline.rs:224-245`）；
  - `restore_metadata` 也作用于本地相对路径（`restore_pipeline.rs:313`）。
  - 远端目标既得不到 symlink，也得不到 ACL/xattr，且本地被污染。
- `RestoreTask::start` 无条件 `create_dir_all(target_dir_base)`（`backup.rs:677-678`），而 NFS/SMB 的 `target_dir_base` 是 `export/sub` 或 `/__smb/...` 的合成路径，会在恢复机本地创建无意义目录，甚至因权限失败导致远程恢复失败。
- 恢复策略只对本地目标生效，远程目标强制 `Replace`（`restore_pipeline.rs:171-173`）。

### 3.8 聚合实现

- AIO `AggregatingTarget::flush_shard_index` 每次都用“本实例的 blobs”重新写 `D_REPO/.AGGR/AGGREGATE_INDEX.bidx`（`aio/aggregation.rs:189-214`），不读取已有索引。
- 本地 `AggregateBackupEngine` 虽 `AggregateIndex::open` 会加载已有记录，但每个 subtask 是独立 engine，最后 flush 的仍可能覆盖（`aggregate_engine.rs:47-52,130-137`）。
- 因此**多 subtask/多 shard 聚合备份会让索引只剩最后一个 subtask 的内容**。fptcli 默认不启用 sharding 掩盖了该问题，但 `fsscan --shard` 路径会触发。
- `ThreadSafeSnowflake` 的 worker id 来自 `process::id() & 0x3FF`（`aggregate/mod.rs:299-300`）。同进程多个 subtask 各自 new 一个 generator，在同一毫秒可能生成相同 blob 名，存在覆盖风险。
- `AggregateLayout::DirLevel` 的 SQLite 索引也只保留每个目录最后 flush 的 subtask 结果。

### 3.9 并发与阶段执行

- hardlink/delete/mtime 是“每个 copy subtask 内部”执行的（`native/backup/local_copy.rs:123-131`；AIO `orchestrator.rs:111-121`）。
- 当 copy 控制文件被分片成 N 个 subtask 时，同一份 delete/hardlink/mtime 控制文件会被**并发执行 N 次**（阶段函数只找 primary：`native/backup/phases.rs:18-79`）。
- 后果：重复删除/重复建链、统计翻倍、并发删除目录时的竞争失败。
- `AIO` 与恢复管线为每个文件 spawn 一个 task 并保存 `JoinHandle`（`aio/pipeline.rs:55-113`、`restore_pipeline.rs:195-343`），`task_handles` 随文件数线性增长，与“百亿文件”目标冲突。

### 3.10 错误传播与可靠性

- `spawn_backup` 里 `run_backup` 的错误只 `eprintln!`，随后设置 terminate；`run_backup` 本身始终 `Ok(())`（`orchestrator.rs:70-77,81-125`）。
- 各 `run_*` pipeline 返回 `()` 且内部只 `log::error!`；未增加 `files_failed` 的失败（如 control 文件打不开、连接中途断开）会被上层当成成功。`produce_entries_for_each` 打开失败只返回 0（`aio/entry.rs:83-97`）。
- 本地 producer 失败也只记录日志，`run_backup_task` 看到 0 failed 就返回成功（`local_copy.rs:87-99`、`backup_impls.rs:645-657`）。
- 扫描失败（`ScanStats.failed_files/dirs`）只用于日志，backup job 不判定失败（`backup_job.rs:229-233,281-289`）。
- 多处 `.unwrap()`（如 `scanner/engine.rs` 读 meta/dcache、`native.rs` 生成控制文件）一旦 panic，terminator 线程无法执行到 `terminate_indicator.store(true)`，`RunningScan.complete()`/`RunningBackup.complete()` 的轮询会永久 hang。

### 3.11 元数据写入细节

- `MetaFileWriter::open` 用 append 模式，但 `offset` 固定初始化为 0（`meta_storage.rs` 的 `open`）。若复用已有非空 meta 文件，返回的 locator 会全部错误。当前依赖“每次新 COPY 目录”规避，属于脆弱假设。
- `MAX_FILE_SIZE` 注释是 2GB，但 offset 是 `u32`，理论上限边界处理不严谨。

---

## 4. 未实现的备份场景

1. **fptcli 通用格式增量**：被 CLI 直接拒绝（`fptcli.rs:454-456`），虽然 core diff 能生成通用格式 delta。
2. **可恢复的增量链**：无 base 链写入/读取/合并机制。
3. **硬链接备份（fptcli）**：扫描端未接线。
4. **隐藏文件/目录备份（fptcli）**：无 CLI 开关且默认跳过。
5. **ACL/xattr 开关语义**：flag 无效；远程源不支持。
6. **owner/group 备份恢复**：元数据无字段。
7. **文件 mtime / 亚秒时间**：未实现。
8. **稀疏文件保真**：未实现。
9. **特殊文件（FIFO/socket/char device）**：未实现且可能挂起。
10. **远程目标 symlink 备份**：AIO 明确跳过。
11. **远程目标文件元数据（mode/ACL/xattr）**：AIO 不写。
12. **Local→SMB 正确目录布局**：`target_prefix` 缺失。
13. **分片备份的统一阶段执行**：设计为重复执行。
14. **多 subtask 聚合索引合并**：会覆盖。
15. **断点续传/崩溃恢复**：状态文件仅写不读。
16. **备份后校验/自愈**：无。
17. **保留策略/自动清理旧副本**：无。
18. **加密/压缩/去重**：无。
19. **磁盘满/配额预检**：无。
20. **SMB 凭据更安全的管理**：仅 URL/参数，无凭据存储/密钥管理。

---

## 5. 未实现的恢复场景

1. **从 NFS/SMB 上的副本恢复**：显式 `Unsupported`。
2. **增量副本恢复 / 基线链恢复**：未实现（实测失败）。
3. **`skip` / `keep-newer` 策略**：CLI 未接线。
4. **硬链接恢复**：CLI 未接线且默认关闭。
5. **文件 mtime 恢复**：未实现；`--mtime` 只恢复目录。
6. **owner/group 恢复**：未实现。
7. **目录权限恢复**：未实现（文件权限仅靠 ACL 副作用）。
8. **远程目标 symlink 恢复**：错误地在本地创建。
9. **远程目标 ACL/xattr 恢复**：错误地作用于本地。
10. **远程目标路径校验**：会本地创建 `export/sub` 或 `/__smb` 合成目录。
11. **稀疏文件恢复**：未实现。
12. **特殊文件恢复**：未实现。
13. **恢复后内容校验**：无。
14. **恢复断点续传**：无。
15. **细粒度恢复 + 增量副本**：同样受 base 链缺失影响。
16. **恢复额外文件清理**：恢复计划不生成 delete 控制文件（`control_plan.rs:277-279`），不会删除目标中多余文件（按设计如此，但也没有“镜像恢复”模式）。

---

## 6. 文档与实现不一致（部分）

- `docs/docs/reference/fptcli.md` 把 `--jobs/--workers/--policy/--hardlinks/--mtime` 写成生效，实际多处未接线。
- `backup-pipeline.md` 称 mtime 阶段恢复 `uid/gid/mode`，实际只恢复目录时间，且 uid/gid 恒 0、mode 不设置。
- `filemeta.rs` 注释称 xattr “format TBD”，实际已是 base64 行格式。
- `copy-layout.md` 写 `meta_00000000.dat`，实际是 `meta_<writer>_<segment>.dat`。
- manifest `copy_type` 文档写 `"incremental"`，实际是 `"inc"`（`type_tag.to_lowercase()`）。
- `src/smb.rs:1-5` 顶部仍写“SMB scanner/copy/restore engines intentionally not wired yet”，与现状不符。
- `Cargo` 中 `agent` 模块仅剩注释（`src/agent.rs` 只有两行注释，`src/agent/` 为空），文档/架构图中的 agent 能力并不存在。

---

## 7. 优化计划

### P0：让已有承诺真正可用（先修正确性）

| 编号 | 任务 | 涉及文件 | 验收标准 |
|---|---|---|---|
| P0-1 | 恢复参数全量接线：`policy`、`hardlinks`、`mtime`、`workers` | `fptcli.rs`、`restore_job.rs`、`subtask.rs`、`restore_impls.rs`、`backup.rs` | `--policy skip/keep-newer` 生效；`--hardlinks` 恢复 inode 相同；`--workers` 改变并发 |
| P0-2 | `base_copy` 恢复链 | `restore_job.rs`、`postjob.rs`、`restore_pipeline.rs`、`copy_plan` | 增量副本可独立恢复出完整目录树；支持多级增量链 |
| P0-3 | 硬链接扫描接线 | `scan.rs`、`fptcli.rs`、`native.rs` | `fptcli backup --hardlink` 生成 hardlink 控制文件；D_REPO 中 inode 一致 |
| P0-4 | Local→SMB `target_prefix` | `frame/backup_impls.rs` | 数据/索引落在 `COPY_*/D_REPO` 下 |
| P0-5 | NFS/SMB 恢复源 staging | `prereq.rs`、`restore_job.rs` | 可从 NFS/SMB 上的 COPY 目录恢复 |
| P0-6 | 远程恢复 target 修正 | `backup.rs`、`restore_pipeline.rs`、`restore_ops` | 远端 symlink/元数据写到远端；不再本地建合成目录 |

### P1：数据保真与默认行为

| 编号 | 任务 | 涉及文件 | 验收标准 |
|---|---|---|---|
| P1-1 | 文件 mtime 保存/恢复 | `control_plan.rs`、`engine.rs`、mtime 模块 | 备份与恢复后文件 mtime 与源一致 |
| P1-2 | `uid/gid` 入元数据并恢复 | `filemeta.rs`、`fstat.rs`、mtime 模块 | owner/group 在本地目标保持 |
| P1-3 | 目录 mode/owner/ACL 恢复 | `restore_pipeline.rs`、`local_metadata.rs` | 目录 `700` 恢复后仍为 `700` |
| P1-4 | 隐藏文件/扫描选项接线 | `scan.rs`、`fptcli.rs`、`fstat.rs` | 新增 `--scan-hidden`、`--scan-acl`、`--scan-xattrs`、`--follow-symlinks` 且真实生效 |
| P1-5 | 远程 symlink/元数据备份 | `aio/executor.rs`、NFS/SMB 传输层 | NFS/SMB 备份保留 symlink 与文件权限 |
| P1-6 | 聚合增量启用 delete/hardlink | `fptcli.rs`、`backup` 阶段 | 聚合增量能删除目标多余文件 |
| P1-7 | 扫描/pipeline 错误必须失败 | `backup_job.rs`、`orchestrator.rs`、`entry.rs` | 扫描失败、control 打不开、连接中断时返回失败 |
| P1-8 | 特殊文件策略 | scanner + copy | 默认跳过并计数；可选 mknod 恢复；FIFO 不再挂起 |

### P2：可扩展性与可靠性

| 编号 | 任务 | 涉及文件 | 验收标准 |
|---|---|---|---|
| P2-1 | 去掉全量 `normalize_control_artifacts` | `scanner.rs` | 扫描直接写逻辑路径，控制文件后处理内存 O(1) |
| P2-2 | 聚合索引分片/合并 | `aio/aggregation.rs`、`aggregate_engine.rs` | 多 subtask 索引不互相覆盖 |
| P2-3 | 修复 Snowflake 进程/线程唯一性 | `aggregate/mod.rs` | 并发 subtask blob 名不冲突 |
| P2-4 | 有界 worker 池替代 per-file spawn | `aio/pipeline.rs`、`restore_pipeline.rs` | 内存/任务数不随文件数线性增长 |
| P2-5 | 控制文件/元数据版本化 | `meta_storage.rs`、control codec | 旧副本可读、格式演进可检测 |
| P2-6 | checksum + fsync | copy 管线、postjob | 备份后可选校验；关键数据落盘 |
| P2-7 | 临时目录清理与状态驱动续跑 | `backup_job.rs`、`restore_job.rs`、`repo.rs` | 失败后可 resume；staging 不泄漏 |
| P2-8 | 全局阶段执行模型 | `backup_job.rs` | hardlink/delete/mtime 全局只执行一次，不再按 subtask 重复 |
| P2-9 | 稀疏文件保真 | copy/restore 管线 | 备份与恢复后 `st_blocks` 接近源 |

### 建议实施顺序

1. **P0-1、P0-3、P0-4**：改动小、收益立竿见影，先修 CLI 承诺与明显回归。
2. **P0-2**：增量能力是产品核心，需单独设计文档 + 多级链测试。
3. **P0-5、P0-6**：远程恢复闭环。
4. **P1-1~P1-5**：数据保真。
5. **P1-6~P1-8、P2**：架构与可靠性优化。

### 测试补充建议

- 新增 `tests/smoke/test_incremental_restore.py`：full → inc → 直接恢复 INC，断言完整目录树。
- 新增 `test_cli_flags.py`：`--policy`、`--hardlinks`、`--mtime`、`--workers`、`--jobs` 的行为断言。
- 扩展 `test_permissions.py`：目录 mode、uid/gid、文件 mtime 断言改为硬失败。
- 新增 `test_hidden.py`：默认行为与 `--scan-hidden` 行为。
- 扩展 transport matrix：NFS/SMB 作为 restore target、NFS/SMB 作为 copy source。
- 新增聚合多 subtask 测试：`fsscan --shard` + 聚合索引完整性。
- 新增特殊文件测试：FIFO/socket 不挂起且行为明确。
- 新增错误注入测试：control 文件缺失/损坏、目标中途不可达、扫描失败必须非 0 退出。

---

## 8. 附：关键证据索引

- 增量无 base 链：`src/frame/postjob.rs:103`、`src/frame/restore_job.rs:172-210`
- 恢复参数丢弃：`src/bin/fptcli.rs:818-822`、`src/frame/subtask.rs:247-255`
- 硬链接扫描未接线：`src/frame/scan.rs:96-116`、`src/native.rs:124-125`、`src/bin/fptcli.rs:508`
- 隐藏文件默认跳过：`src/scanner/options.rs:224`、`src/native/scanner.rs:356-360`
- ACL/xattr flag 无效：`src/native/fstat.rs:54-75`
- 文件 mtime 未保存：`src/scanner/engine.rs:312-321`、`src/native/backup/mtime.rs:163-190`
- uid/gid 缺失/硬编码：`src/scanner/metadata/filemeta.rs:28-62`、`src/scanner/engine.rs:316-317`
- 远程备份丢 symlink：`src/backup/aio/executor.rs:35-38`
- 远程恢复用错 RestoreOps：`src/backup.rs:790,823`、`src/backup/restore_pipeline.rs:224-245,313`
- Local→SMB 前缀缺失：`src/frame/backup_impls.rs:484-501`、`src/backup.rs:332`
- NFS/SMB 恢复源未实现：`src/frame/prereq.rs:196-198,216-218`
- 聚合索引覆盖：`src/backup/aio/aggregation.rs:189-214`、`src/backup/aggregate/aggregate_engine.rs:47-52,130-137`
- 阶段按 subtask 重复：`src/native/backup/local_copy.rs:123-131`、`src/backup/aio/orchestrator.rs:111-121`
- 错误吞噬：`src/backup/aio/orchestrator.rs:70-77,81-125`、`src/backup/aio/entry.rs:83-97`
- 状态文件仅写不读：`src/frame/backup_job.rs:362,393-415`、`src/frame/repo.rs:132`
- 控制文件整体重写：`src/scanner.rs:58-100` 及后续函数
