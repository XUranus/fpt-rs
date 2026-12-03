# fpt-rs 修复与优化计划（对齐设计版 12.3）

> 本文在 `plan/12.3/issue.md` 的基础上，按以下设计基线重新校准：
> - Meta（FileMeta/DirMeta/XMeta）与 Cache（FileCache/DirCache）是**全量文件系统描述**，随副本存放于 META 仓。
> - Control 文件是 Scanner 生成、Backup 引擎执行的操作指令；每种 Control 可有多个，每个对应一个子任务。
> - 普通副本（快照格式）要支持挂载，必须保留文件内容、元数据、软链接、硬链接，可能使用全部四阶段。
> - 聚合副本只用于恢复，小文件聚合为 blob + SQLite/二进制索引；不关注副本内元数据与特殊文件，通常只用 Copy 阶段。
> - 永久增量 = 基于普通副本克隆后应用增量，生成“合成全量”新副本，可直接恢复。
> - 增量 = 基于聚合副本链生成增量副本，恢复时需要沿副本链读取多个副本。
>
> 目标：修正与设计不一致的实现，补齐缺失场景，并给出可执行的分阶段计划、验收标准和测试矩阵。

---

## 1. 设计基线（本计划采用的目标语义）

### 1.1 副本格式与备份方式

| 副本格式 | 首次备份 | 后续备份 | 恢复方式 | 元数据/特殊文件 |
|---|---|---|---|---|
| 普通副本（快照） | 全量备份 | 永久增量（克隆基线 + 应用差异） | 直接恢复单个副本 | 必须保留：mode、owner、mtime、ACL、xattr、安全描述符、软链接、硬链接、特殊文件 |
| 聚合副本 | 全量备份 | 增量（新副本只存增量） | 沿副本链恢复 | 副本内不创建特殊文件；由 Meta/Cache 描述；恢复端按需重建 |

### 1.2 控制文件语义

| 控制文件 | 生成时机 | 执行时机 | 说明 |
|---|---|---|---|
| CopyControl | 全量/增量扫描 | 备份与恢复 | 文件/目录创建、数据拷贝、软链接创建、元数据设置、覆盖/跳过策略 |
| DeleteControl | 仅增量 Diff | 备份（普通副本原地增量）/恢复链 | 删除目标端多余文件/目录 |
| HardlinkControl | 全量/增量（存在硬链接时） | Copy/Delete 之后 | 在目标端创建硬链接 |
| MtimeControl | 全量/增量 | 最后 | **仅目录** mtime/atime；文件元数据属于 Copy 阶段 |

设计约定的执行顺序：**Copy → Delete → Hardlink → Mtime**。
当前实现存在两处偏差：
- 备份 follow-up 顺序是 Hardlink → Delete → Mtime（`src/native/backup/phases.rs:18-79`）。
- 恢复阶段顺序是 Copy → Hardlink → Delete → Mtime（`src/frame/restore_job.rs:229`）。
需要统一为设计顺序，或在设计文档中明确调整并同步代码。

### 1.3 Manifest / 副本链

- 普通副本：`copy_type=full` 或永久增量产生的**合成全量**副本，`base_copy` 可作为审计信息，但恢复不依赖链。
- 聚合副本：`copy_type=full` / `incremental`，必须记录链信息（建议 UUID 链而非绝对路径），恢复时按链解析数据。
- 当前 `base_copy` 存绝对路径（`src/frame/postjob.rs:103`、`backup_job.rs:255-258`），副本迁移后失效，且恢复端完全未读取。

---

## 2. 对既有发现的对齐修正

这部分很重要：有些问题在“通用备份工具”视角下是缺陷，但按上述设计是**有意行为**；有些则确实是实现偏差。

| 既有发现 | 对齐后的结论 | 处理方式 |
|---|---|---|
| 增量副本无法单独恢复 | **分两类**：普通永久增量应生成合成全量，可直接恢复（当前未实现克隆步骤）；聚合增量必须链式恢复（当前未实现链解析）。 | 分别实现，不能混为一谈 |
| 聚合增量强制关闭 delete/mtime/hardlink | **部分正确**：聚合增量不应执行 Mtime/Hardlink；但 DeleteControl 应生成并在恢复链语义中体现。当前 fptcli 只允许聚合增量且删除不生效，是缺口。 | 明确删除语义（见 §7 待确认项） |
| 远程目标备份跳过 symlink | **聚合副本**：符合设计（副本内不创建特殊文件）；**普通副本**：缺陷，必须创建软链接。 | 按 format 分支处理 |
| 远程目标备份不写元数据 | **聚合副本**：符合设计；**普通副本**：缺陷。 | 按 format 分支处理 |
| 文件 mtime 未保留 | **缺陷不在 MtimeControl**：MtimeControl 按设计只处理目录。文件 mtime 应由 Copy 阶段设置，当前 Copy 阶段与 AIO 传输层都没做。 | 在 Copy 阶段补齐文件元数据 |
| 目录权限丢失 | **缺陷**：Copy 阶段 mkdir 后应设置目录元数据；当前只有本地 copy 对目录调用 xattr/ACL，mode/owner 未设置。 | 在 Copy 阶段补齐目录元数据 |
| 硬链接在 fptcli 中丢失 | **聚合副本**：符合设计（不关注硬链接）；**普通副本**：缺陷，Scanner 未生成 HardlinkControl。 | 仅普通副本路径必须修复 |
| mtime 阶段只处理目录 | **符合设计**，不是缺陷。真正缺口是 Copy 阶段未设置文件 mtime。 | 修正问题描述与实现位置 |
| 恢复策略仅本地生效 | **缺陷**：CopyControl 设计上包含 overwrite/skip，应在所有目标生效。 | 全传输实现 |
| NFS/SMB 作为恢复源未实现 | **缺陷**：恢复应支持从副本所在任意传输读取。 | 实现 staging/prefetch 与远端数据读取 |
| 隐藏文件默认排除 | 设计未规定默认排除；作为通用备份工具，默认丢失点文件不可接受。 | 暴露扫描选项并评估默认值 |
| ACL/xattr 开关无效 | 设计把 ACL/SD 归入 XMeta；开关应真实控制生成。当前 flag 完全未使用。 | 修正 fstat 与扫描选项 |

---

## 3. 新发现的设计偏差与问题

### 3.1 Meta 模型与设计不一致（XMeta 缺失）

设计：FileMeta/DirMeta 只放**定长**字段；文件名、路径、软链接目标、ACL、安全描述符等变长信息放 **XMeta**。

现状：
- `MetaCommon` 直接内联 `name: String`、`security_descriptor: Option<String>`、`posix_access_acl: Option<String>`、`xattributes: Option<String>`、`symlink_target_path: Option<String>`（`src/scanner/metadata/filemeta.rs:28-62`）。
- `DirMeta.path: String` 也内联。
- 元数据文件是 TLV + bincode，能工作，但没有 XMeta 分层、没有格式版本、没有稳定布局。

影响：
- 与设计目标不一致；
- 无法独立演进 XMeta；
- 后续压缩/复用/跨版本兼容困难。

### 3.2 调度模型与设计不一致

设计：**每个控制文件对应一个子任务**，调度器按阶段执行 Copy/Delete/Hardlink/Mtime。

现状：
- `BackupJob` 只发现 copy 控制文件（`src/frame/backup_job.rs:236,283`）；
- 每个 copy 子任务内部再执行 hardlink/delete/mtime（`src/native/backup/local_copy.rs:123-131`、`src/backup/aio/orchestrator.rs:111-121`）；
- 多 copy 分片时，阶段会被重复执行 N 次；
- 普通副本的 Delete/Hardlink/Mtime 无法作为独立子任务调度；
- `max_concurrent_subtasks` 完全未使用（`src/frame/backup_job.rs:89`）。

这是与设计最核心的结构偏差，必须优先修正。

### 3.3 普通副本的“永久增量”未实现

- fptcli 直接拒绝 common + incremental（`src/bin/fptcli.rs:454-456`）。
- 即使绕过 CLI，当前流程也是写入**新的空 COPY 目录**，没有“克隆基线”的步骤。
- 设计要求的“克隆原副本 → 应用 Copy/Delete/Hardlink/Mtime → 得到合成全量副本”完全缺失。
- 因此普通副本只有全量备份可用，永久增量场景未实现。

### 3.4 聚合增量链恢复未实现

- 恢复只读目标副本自己的 `D_REPO` 与索引（`src/backup/restore_pipeline.rs:77-140`）。
- `base_copy` 未读取（`src/frame/restore_job.rs:172-210`）。
- 没有“从最新副本向基线回溯查找文件数据”的逻辑。
- 已实测：聚合增量副本恢复时未变更文件全部失败。

### 3.5 Control 文件集合与格式不匹配

| 场景 | 设计控制文件 | 当前实现 |
|---|---|---|
| 普通副本全量 | Copy + Hardlink(可选) + Mtime | Copy + Mtime；Hardlink 仅 legacy `fsscan --scan-hardlinks` |
| 普通副本永久增量 | Copy + Delete + Hardlink(可选) + Mtime | 不支持；Diff 不生成 Hardlink |
| 聚合副本全量 | 仅 Copy（可生成其它但不执行） | Copy + Mtime；Hardlink 缺失 |
| 聚合副本增量 | Copy + Delete（不执行 Mtime/Hardlink） | 生成 Copy + Delete + Mtime；fptcli 强制关闭 delete 执行 |
| 恢复（全量） | Copy + Hardlink + Mtime | 当前生成 Copy + Hardlink + Mtime（顺序需调整） |
| 恢复（聚合链） | 需链解析 | 未实现 |

### 3.6 CopyControl 缺少“元数据设置”和“覆盖策略”语义

设计明确 Copy 阶段负责：创建、拷贝、mklink、close、覆盖/跳过策略、ACL/Mtime/安全描述符设置。

现状：
- `FileControlEntry`/`DirControlEntry` 只有 diff 类型和 meta locator，没有策略字段；
- 恢复策略是运行时参数，且仅本地生效；
- 元数据恢复分散在 `restore_metadata`、`restore_common_metadata`，本地/远程不一致。

### 3.7 普通副本的远端元数据能力缺失

- AIO 执行器只写数据（`src/backup/aio/executor.rs:34-116`）；
- NFS/SMB 没有“设置 mode/uid/gid/mtime/ACL/SD”的统一接口；
- 本地 copy 也没有完整设置 mode/uid/gid/mtime，只设置了 xattr/ACL。

### 3.8 恢复目标传输层错误

- 恢复始终使用 `LocalRestoreOps`（`src/backup.rs:790,823`）；
- 远端目标会本地创建 symlink、可能污染 CWD；
- `RestoreTask::start` 无条件本地 `create_dir_all(target_dir_base)`（`src/backup.rs:677-678`），对 NFS/SMB 会创建合成路径。

### 3.9 其他新增问题

- `ScanConfig.enable_aggregation`、`max_aggregate_blob_size`、`aggregate_file_threshold` 扫描端完全未使用（只影响备份阶段），配置语义混乱。
- `scan_acl`/`scan_xattrs` flag 无效，fstat 无条件采集（`src/native/fstat.rs:54-75`）。
- 聚合索引在多个 subtask 间会互相覆盖（`src/backup/aio/aggregation.rs:189-214`）。
- 聚合 blob 名 Snowflake 生成器在同一进程多 subtask 下可能冲突（`src/backup/aggregate/mod.rs:299-300`）。
- 阶段顺序与设计顺序不一致（见 §1.2）。
- `copy_type` manifest 值 `inc` 与文档/设计中的 `incremental` 不一致。
- 特殊文件（FIFO/socket/char device）在普通副本中未正确处理，可能挂起或丢失。
- 无内容校验、无 fsync、无链完整性校验。
- 状态文件只写不读，无断点续跑。

---

## 4. 目标能力矩阵

### 4.1 备份阶段矩阵

| 格式/方式 | Scanner 输出 | Backup 执行阶段 | 结果 |
|---|---|---|---|
| 普通全量 | 全量 Meta/Cache + Copy + Hardlink(可选) + Mtime | Copy → (Delete 无) → Hardlink → Mtime | 可挂载快照副本 |
| 普通永久增量 | 全量 Meta/Cache + Diff 的 Copy/Delete + Hardlink + Mtime | 克隆基线 → Copy → Delete → Hardlink → Mtime → 新 Meta/Cache | 合成全量快照副本 |
| 聚合全量 | 全量 Meta/Cache + Copy | Copy | 聚合全量副本 |
| 聚合增量 | 全量 Meta/Cache + Diff 的 Copy/Delete | Copy（Delete 持久化，供链恢复/清理使用） | 聚合增量副本 + 链 |

### 4.2 恢复矩阵

| 副本 | 数据来源 | 元数据/特殊文件 | 策略 |
|---|---|---|---|
| 普通全量/合成全量 | 单副本 D_REPO | 按 Meta/Cache 完整恢复 | CopyControl 的 overwrite/skip 策略 |
| 聚合全量 | 单副本 blob + 索引 | 按 Meta/Cache 恢复内容；特殊文件/元数据策略需确认 | 策略需支持 |
| 聚合增量 | 目标副本 + 链上历史副本（新→旧查找） | 以目标副本 Meta 为准；历史副本补数据 | 策略需支持 |
| 任意副本源 | local/NFS/SMB | 需 staging M/C 与远端数据读取 | 全传输 |

---

## 5. 详细修复计划

任务编号仅用于跟踪，优先级：P0 必须、P1 应做、P2 可后续。

### 工作流 A：调度与阶段模型（P0）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| A1 | 引入**阶段化调度器**：按 `Copy → Delete → Hardlink → Mtime` 枚举控制文件，每个控制文件一个 subtask，按阶段顺序等待上一阶段全部完成 | `frame/backup_job.rs`、`frame/subtask.rs`、`frame/control_files.rs` | 多个 Copy 控制文件不会再重复执行 Delete/Hardlink/Mtime；`--jobs` 控制阶段内并发 |
| A2 | 普通副本：Delete/Hardlink/Mtime 作为独立阶段任务执行 | 同上 + 各传输 phases | 普通增量克隆后能正确删除、建链、修目录时间 |
| A3 | 聚合副本：只调度 Copy；增量生成/持久化 DeleteControl，但备份阶段不执行（或按 §7 决策执行） | `backup_job.rs`、`fptcli.rs` | 聚合备份不再因多 subtask 重复阶段 |
| A4 | 统一阶段顺序为 Copy → Delete → Hardlink → Mtime，并同步恢复调度 | `backup_job.rs`、`restore_job.rs`、`native/backup/phases.rs` | 备份/恢复阶段顺序与设计一致 |
| A5 | 让 `max_concurrent_subtasks` 真正限制阶段内并发 | `backup_job.rs`、`restore_job.rs` | `--jobs` 行为可观测 |
| A6 | 任务失败语义：任一阶段错误/文件失败数 > 0 必须让 Task 失败并记录状态 | `backup_job.rs`、`backup_impls.rs`、`restore_job.rs` | 错误注入测试非 0 退出 |

### 工作流 B：元数据/Cache/Control 模型（P1，B1/P2）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| B1 | 按设计拆分 **XMeta**：FileMeta/DirMeta 保留定长字段；文件名、路径、软链接、ACL、SD、xattr 移入 XMeta，并建立引用（meta_loc/xmeta_id） | `scanner/metadata/*`、`fstat.rs`、`fwrite_meta.rs` | 新格式可读写；旧副本有兼容/迁移策略 |
| B2 | 元数据文件增加 magic/version/endianness 头；Cache 文件增加版本 | `meta_storage.rs`、`cache_storage.rs` | 可检测不兼容格式并给出明确错误 |
| B3 | 时间戳改为 u64（或带纳秒结构），不再使用 u32 秒 | `filemeta.rs`、fstat、mtime | 支持亚秒且无 2106 问题 |
| B4 | CopyControl 增加元数据设置动作与覆盖/跳过策略（或明确策略由运行时注入并跨传输实现） | `filecontrol.rs`、`control_codec.rs`、`copy_plan.rs` | 备份/恢复策略一致生效 |
| B5 | 按格式裁剪控制文件：普通副本生成 Copy/Delete/Hardlink/Mtime；聚合全量只 Copy；聚合增量 Copy/Delete（Mtime/Hardlink 不生成或明确标记忽略） | `scanner/engine.rs`、`control_plan.rs`、`native.rs` | 控制文件集合与 §4.1 一致 |
| B6 | 普通永久增量的 Diff 增加 HardlinkControl；聚合增量不生成 Mtime/Hardlink | `scanner/metadata/diff.rs`、`engine.rs` | 场景测试通过 |
| B7 | Cache/Diff 优化：dcache 有序落盘；Diff 流式归并；文件 hash 排除 atime；元数据变更不重复拷贝数据 | `diff.rs`、`engine.rs`、`filecache.rs` | 增量只拷贝数据变化或必要元数据；大目录内存可控 |
| B8 | 恢复控制文件生成：按副本格式/链生成 Copy（+Delete/Hardlink/Mtime 仅在需要时） | `control_plan.rs`、`restore_job.rs` | 恢复计划符合 §4.2 |

### 工作流 C：Scanner 与扫描选项（P0/P1）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| C1 | 打通 `scan_hidden`、`scan_acl`、`scan_xattrs`、`follow_symlinks`、`skip_entries` 到 fptcli/fptserver | `bin/fptcli.rs`、`frame/scan.rs`、`frame/scanner_impls.rs`、`fstat.rs` | 选项真实改变扫描结果 |
| C2 | 普通格式必须生成 HardlinkControl：fptcli 扫描默认/按需启用 hardlink 索引 | `frame/scan.rs`、`native.rs`、`scanner/engine.rs` | `fptcli backup --hardlink` 结果 inode 一致 |
| C3 | 聚合格式不依赖 Hardlink/Mtime；扫描可跳过相关采集以省开销 | scanner options | 聚合备份性能提升且行为不变 |
| C4 | 特殊文件建模：普通副本记录类型并支持 mknod/跳过策略；聚合副本只记录元数据 | `native/scanner.rs`、`fstat.rs`、copy 管线 | FIFO 不再挂起；普通副本可重建或显式跳过 |
| C5 | 扫描失败（failed_files/dirs）作为任务失败或显式告警策略 | `backup_job.rs`、`fptcli.rs` | 失败可见、可配置 |

### 工作流 D：普通副本保真（P0/P1）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| D1 | Copy 阶段统一应用文件元数据：mode、uid/gid、mtime/atime、ACL、xattr、Windows SD | `native/backup/local_*`、`backup/aio/*`、各传输 writer | 备份与恢复后文件元数据与源一致 |
| D2 | Copy 阶段统一应用目录元数据；MtimeControl 最后修正目录时间 | 同上 | 目录 mode/owner 保留，目录 mtime 正确 |
| D3 | 普通副本各传输都支持软链接创建（local/NFS/SMB） | `aio/executor.rs`、`nfs/smb writer` | 远端普通备份保留 symlink |
| D4 | 文件 mtime 不再依赖 MtimeControl | `control_plan`、copy | 文件 mtime 在 D_REPO 与恢复目标均正确 |
| D5 | 稀疏文件在 copy/restore 中保持 hole（至少 Linux/Windows 目标） | `local_block.rs`、`local_fs.rs` | `st_blocks` 与源接近 |
| D6 | 普通副本不需要改动聚合索引/聚合语义 | — | 与聚合路径隔离 |

### 工作流 E：聚合副本与副本链（P0/P1）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| E1 | Manifest 记录链：`copy_uuid`、`base_copy_uuid`、链列表；尽量使用相对引用/UUID，避免绝对路径迁移失效 | `postjob.rs`、`backup_job.rs`、`restore_job.rs` | 副本移动后链仍可解析 |
| E2 | 聚合增量恢复实现链数据查找：对每个文件按“目标副本 → 逐级 base”查询聚合索引，命中即读 blob；目标副本 Meta 为准 | `restore_pipeline.rs`、`aggregate_restore.rs`、`restore_job.rs` | 已实测失败的场景恢复完整 |
| E3 | 聚合索引按 subtask/副本隔离或合并，避免覆盖；多 subtask 并发写安全 | `aio/aggregation.rs`、`aggregate_engine.rs` | `fsscan --shard` + 聚合场景索引完整 |
| E4 | 修复 Snowflake 唯一性（进程+线程/实例 id），或改为每副本随机前缀 | `aggregate/mod.rs` | 并发 blob 名不冲突 |
| E5 | 明确聚合增量 Delete 语义：推荐以目标副本完整 Meta 表达“删除后的视图”，DeleteControl 作为审计/清理信息；如需回放式恢复则实现链式控制文件回放 | 设计决策 + `restore_job.rs` | 删除文件在恢复结果中不存在 |
| E6 | 聚合恢复的特殊文件/元数据策略落地（按 §7 决策） | `restore_pipeline.rs` | 行为有明确测试 |

### 工作流 F：普通永久增量（P0）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| F1 | 实现基线克隆：新 COPY 目录由 base 副本克隆（优先 reflink，退化到 copy/hardlink+cow 策略） | `frame/backup_job.rs`、`repo.rs` | 新副本初始等于基线 |
| F2 | 在克隆副本上执行 Copy → Delete → Hardlink → Mtime | `backup_job`、subtask | 结果等于源端当前状态 |
| F3 | 用本次全量 Meta/Cache 替换克隆副本的 M_REPO；更新 manifest 为合成全量 | `backup_job.rs`、`postjob.rs` | 新副本可独立恢复/挂载 |
| F4 | CLI 支持 `--format common --incremental-base` | `bin/fptcli.rs` | 文档与行为一致 |
| F5 | 克隆失败/空间不足的回滚与清理 | `backup_job.rs` | 不留半成品 COPY |

### 工作流 G：恢复参数与传输（P0）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| G1 | 全量接线 `policy`、`hardlinks`、`mtime`、`workers`、`jobs` | `fptcli.rs`、`restore_job.rs`、`subtask.rs`、`restore_impls.rs` | CLI 行为可验证 |
| G2 | 为 local/NFS/SMB 实现正确的 `RestoreOps`/元数据应用；删除 `LocalRestoreOps` 误用 | `restore_ops.rs`、`nfs/smb`、`backup.rs` | 远端 symlink/元数据写到远端 |
| G3 | 远端目标不再本地 `create_dir_all(export/sub)`；改为传输层验证/创建 | `backup.rs`、`prereq.rs` | 无本地污染、无假失败 |
| G4 | 恢复策略在 Copy 阶段按目标传输执行（文件/目录/symlink） | `restore_pipeline.rs`、copy plan | skip/keep-newer 全目标生效 |
| G5 | 从 NFS/SMB 副本恢复：staging M/C、远端 D_REPO 读取/聚合索引读取 | `prereq.rs`、`restore_job.rs`、`restore_pipeline.rs` | 远程副本可恢复 |
| G6 | 恢复链（聚合）与单副本（普通）恢复分派 | `restore_job.rs` | 两类副本均通过矩阵测试 |

### 工作流 H：可靠性与可扩展（P1/P2）

| ID | 任务 | 关键文件 | 验收 |
|---|---|---|---|
| H1 | 错误传播：pipeline/connect/producer 失败必须返回错误并计入 stats；禁止静默成功 | `orchestrator.rs`、`aio/pipeline.rs`、`restore_pipeline.rs`、`entry.rs` | 错误注入测试 |
| H2 | panic 安全：terminator 使用 guard/`catch_unwind`，完成标志必定设置 | `native.rs`、`orchestrator.rs`、任务线程 | 不再挂死 |
| H3 | AIO/恢复改为有界 worker 池，移除 per-file JoinHandle 累积 | `aio/pipeline.rs`、`restore_pipeline.rs` | 内存随并发而非文件数增长 |
| H4 | 去掉全量 `normalize_control_artifacts` 重写；扫描直接写逻辑路径 | `scanner.rs`、control writer | 后处理内存 O(1) |
| H5 | checksum（可选）+ fsync + 备份后校验模式 | copy 管线、postjob | 可检测/抵御损坏 |
| H6 | 临时 staging/恢复计划目录清理；状态文件驱动 resume | `backup_job.rs`、`restore_job.rs`、`repo.rs` | 无临时泄漏；可续跑 |
| H7 | 元数据 writer 复用 offset 修复；文件大小/offset 边界 | `meta_storage.rs` | 重开文件 locator 正确 |
| H8 | 磁盘满/配额预检与明确错误 | prereq、copy | 失败可控 |

### 工作流 I：CLI、文档与兼容（P1/P2）

| ID | 任务 | 说明 |
|---|---|---|
| I1 | CLI 增加扫描选项：`--scan-hidden`、`--scan-acl`、`--scan-xattrs`、`--follow-symlinks`、`--skip-entry` |
| I2 | CLI 区分并校验场景：普通全量/普通永久增量/聚合全量/聚合增量；非法组合明确报错 |
| I3 | 修正 `copy_type` 为 `full/incremental` 或文档统一为 `inc`；建议用设计术语 |
| I4 | 更新 `docs/`：控制文件阶段顺序、聚合恢复链、普通永久增量、元数据/XMeta、参数行为 |
| I5 | 修正 `src/smb.rs` 顶部过期注释；补 agent 模块状态说明 |
| I6 | 提供旧副本迁移/只读兼容策略（若引入 XMeta/版本头） |

---

## 6. 建议实施顺序与里程碑

### 里程碑 M1：正确性对齐（P0）
- A1-A6（阶段化调度、阶段顺序、并发、失败语义）
- C1-C2（扫描选项、普通副本硬链接）
- G1-G4（恢复参数、传输 RestoreOps、目标路径、策略）
- E1（manifest 链）
- 产出：CLI 承诺可用；普通全量可挂载；恢复策略全目标生效。

### 里程碑 M2：普通副本完整能力
- D1-D4（Copy 阶段元数据/软链接/文件 mtime）
- F1-F5（永久增量克隆）
- B4-B6（控制文件语义/格式裁剪/Diff Hardlink）
- 产出：普通全量 + 永久增量端到端通过；可挂载、可独立恢复。

### 里程碑 M3：聚合副本链
- E2-E6（链恢复、索引隔离、Snowflake、Delete 语义）
- G5-G6（远程副本源恢复、分派）
- 产出：聚合全量 + 多级增量链恢复通过。

### 里程碑 M4：保真与可靠性
- D5-D6（稀疏等）
- H1-H8（错误、panic、有界并发、校验、resume）
- C3-C4（特殊文件）
- 产出：大文件集、异常注入、特殊文件测试通过。

### 里程碑 M5：格式演进与文档
- B1-B3（XMeta、版本、时间戳）
- B7（Cache/Diff 流式）
- I1-I6（CLI/文档/兼容）
- 产出：格式可演进，文档与实现一致。

---

## 7. 需要确认的设计决策

以下问题会显著影响实现，建议在动手前定稿：

1. **聚合增量的 DeleteControl 语义**
   - 方案 A（推荐）：以目标副本的完整 Meta 表达删除后的视图；链恢复时只按 Meta 生成全量 CopyControl，并按链查找数据。DeleteControl 仅用于审计/未来清理，不参与恢复。
   - 方案 B：恢复时按链回放每个副本的 CopyControl + DeleteControl。
   - 影响：E2/E5 的实现复杂度、恢复性能、元数据来源。
2. **聚合副本恢复的保真范围**
   - 是否恢复文件权限/owner/mtime/xattr/ACL/软链接？设计说“聚合副本不关注副本里文件的元数据信息、特殊文件”，但又说“依赖 Meta/Cache 文件描述”。
   - 建议明确：内容必恢复；软链接按 Meta 重建；硬链接不重建（或可选）；文件元数据按 Meta 恢复（推荐，成本低且 Meta 全量存在）。
3. **永久增量的克隆机制**
   - reflink（最优）、硬链接+写时复制、整树复制（最差）三选一或按文件系统自动选择。
   - 若用硬链接克隆，Copy 覆盖时必须先断链，避免修改基线。
4. **XMeta 的字段边界**
   - 哪些字段进入 XMeta：name/path/symlink/ACL/SD/xattr 是否全部？Cache 是否需要引用 name 的 XMeta？
   - 是否需要 XMeta 压缩/共享（例如相同 ACL 复用）。
5. **阶段顺序**
   - 是否确认 Copy → Delete → Hardlink → Mtime？特别是 Delete 在 Hardlink 前是否会与硬链接组冲突（理论上不会，因为硬链接组来自当前源）。
6. **恢复策略粒度**
   - skip/keep-newer 是否应用于目录、软链接、硬链接？keep-newer 对目录如何处理？
7. **base_copy 引用方式**
   - 绝对路径、相对路径、UUID、还是 target 内相对目录？建议 UUID + 同 target 根下查找，Manifest 记录链列表。
8. **聚合增量是否需要 MtimeControl/HardlinkControl 文件**
   - 设计描述有“可能生成但不执行”和“不生成”两种表述，需要统一。

---

## 8. 测试计划

### 8.1 场景矩阵

| 场景 | 断言 |
|---|---|
| 普通全量：备份→恢复 | 内容、mode、uid/gid、mtime、ACL/xattr、软链接、硬链接、目录权限、特殊文件策略 |
| 普通永久增量：全量→修改/新增/删除→永久增量→恢复 | 结果等于当前源；可直接恢复、可挂载；基线未被修改 |
| 普通永久增量多级 | 连续多次永久增量，合成全量正确 |
| 聚合全量：备份→恢复 | 内容完整；按 §7 决策验证元数据/软链接 |
| 聚合增量：全量→多次增量→恢复目标副本 | 未变更文件从链上恢复；删除文件不出现；新增/修改正确 |
| 聚合增量链中间副本恢复 | 恢复到该时间点视图正确 |
| 聚合增量副本迁移 | 修改 target 路径后链仍可恢复（若采用 UUID/相对引用） |
| 传输矩阵 | local/NFS/SMB 作为 source、target、copy source 的合法组合 |
| 策略 | replace/skip/keep-newer 在 local/NFS/SMB 目标上均正确 |
| 扫描选项 | hidden、ACL/xattr、follow-symlinks、skip-entry 行为 |
| 并发 | `--jobs` 下多 Copy 控制文件、Delete/Hardlink/Mtime 只执行一次 |
| 聚合多 subtask | 索引不丢失、blob 名不冲突 |
| 特殊文件 | FIFO/socket/device 不挂起、行为明确 |
| 错误注入 | control 缺失/损坏、目标中途不可达、扫描失败、磁盘满 → 非 0 且状态正确 |
| 格式版本 | 旧副本读取/迁移策略 |

### 8.2 建议新增/扩展测试文件

- `tests/smoke/test_incremental_restore.py`（聚合链 + 普通永久增量）
- `tests/smoke/test_permanent_incremental.py`
- `tests/smoke/test_cli_flags.py`
- `tests/smoke/test_hidden.py`
- `tests/smoke/test_metadata_fidelity.py`（mode/owner/mtime/ACL/xattr）
- `tests/smoke/test_hardlink_fptcli.py`
- `tests/smoke/test_aggregate_shards.py`
- `tests/smoke/test_special_files.py`
- `tests/smoke/test_restore_policy_matrix.py`
- `tests/smoke/test_error_injection.py`
- 扩展 `tests/smoke/test_transport_matrix.py`：NFS/SMB 作为 restore target、NFS/SMB 作为 copy source。

### 8.3 现有测试需要加严

- `test_permissions.py`：当前对权限不一致仅 warning；应改为失败（在普通副本路径）。
- `test_sparse.py`：增加 `st_blocks` 断言（普通副本）。
- `test_symlinks.py`：远程普通副本必须保留 symlink；聚合副本按决策断言。
- `test_incremental.py`：当前是 legacy fsbackup + 克隆基线方式；应新增 fptcli 永久增量路径。
- `test_transport_matrix.py`：当前只测本地恢复目标；需覆盖远端恢复目标与远端恢复源。

---

## 9. 与 `issue.md` 的关系

- `issue.md` 记录的是“现状问题快照”，其中部分“缺陷”按本次设计对齐后属于**聚合格式的有意行为**（远程聚合不建 symlink、不写元数据等），已在 §2 修正。
- 本文件是执行计划：以设计语义为准，按 A-I 工作流拆分任务，并明确 P0/P1/P2、验收标准和测试矩阵。
- 后续若设计决策（§7）变化，应优先更新本文件与相关测试，再改代码。

---

## 10. 风险与注意事项

1. **XMeta/格式变更风险最高**：会破坏旧副本读取；建议最后做，或先做版本头 + 兼容读取。
2. **永久增量克隆的空间/性能**：需先确认目标文件系统能力（reflink 支持），否则整树复制可能比全量还慢。
3. **聚合链恢复的索引一致性**：必须保证每个副本的索引完整；否则链恢复会静默漏文件。
4. **阶段化调度改动面大**：会触及 backup job、subtask、各传输 phases、fptserver；需要充分回归。
5. **远程元数据能力**：NFS/SMB 的 chmod/chown/utimes/xattr 支持不一致，需要能力探测和明确降级策略。
6. **策略语义**：skip/keep-newer 对目录/软链接/硬链接需要定义清楚，避免恢复结果不可预期。

---

## 11. 执行进度（持续更新）

### 11.1 本轮已落地（已通过构建与 smoke 回归）

| 任务 | 状态 | 说明 |
|---|---|---|
| G1 恢复参数接线 | 完成 | `--policy/--hardlinks/--mtime/--workers/--jobs` 已贯通 CLI → RestoreJob → Subtask → RestoreOption |
| A4 阶段顺序 | 完成 | 备份/恢复统一为 Copy → Delete → Hardlink → Mtime |
| A5 backup `--jobs` | 完成（当前模型） | copy 控制文件按 `max_concurrent_subtasks` 分批并发；阶段化调度仍待 A1-A3 |
| D2/D4 文件元数据 | 部分完成 | 本地 Copy 阶段设置 mode/atime/mtime；目录 mode 在 Mtime 阶段设置；uid/gid 待元数据字段扩展 |
| C1/C2 扫描选项 | 部分完成 | 新增 `--scan-hidden/--follow-symlinks/--no-scan-acl/--no-scan-xattrs/--scan-hardlinks/--skip-entry`；普通副本默认构建 hardlink 索引 |
| 普通副本硬链接 | 完成 | `fptcli backup --hardlink` 可生成 hardlink 控制文件；恢复 `--hardlinks` 可重建 inode |
| 普通副本永久增量 | 完成（本地） | 新增 `crates/repoclone` reflink/copy 克隆工具；`--format common --incremental-base` 先克隆基线再应用 delta |
| E1 Manifest 链 | 完成 | Manifest 新增 `chain: Vec<String>`（oldest→current），兼容旧 manifest |
| E2 聚合增量链恢复 | 完成（本地） | 按链回放每个副本的 CopyControl + DeleteControl；hardlink/mtime 从最新副本 Meta 重新生成 |
| E5 聚合增量 Delete | 完成 | DeleteControl 在恢复链回放时生效；已实测删除文件不会出现在恢复结果 |
| Local→SMB target_prefix | 完成 | 数据/索引落在 `COPY_*/D_REPO` 下 |
| 恢复策略 | 完成（本地） | replace/skip/keep-newer 已实测生效 |
| 增量 hardlink 目标选择 | 完成 | 永久增量 hardlink 阶段优先选择 mtime 与当前扫描一致的成员作为 target，避免链接到未更新的旧成员 |

### 11.2 回归结果

- `cargo check` / `cargo test`：通过
- `python -m pytest tests/smoke/ -q`：16 passed, 4 skipped（未配置 NFS/SMB）
- 手工验证：
  - 聚合 full → 修改/新增/删除 → 聚合 inc → 恢复 INC：`fsdiff` 完全一致
  - 普通 full → 修改/新增/删除 → 永久增量 → 恢复：内容、隐藏文件、mode、文件 mtime、硬链接均一致
  - `--policy skip/keep-newer`、`--scan-hidden`、`--hardlinks` 行为符合预期

### 11.3 下一步（优先）

1. **A1-A3 阶段化调度器**：把 Delete/Hardlink/Mtime 从 copy 子任务中拆出，按阶段全局调度；修复 sharded 场景重复执行。
2. **G2/G3/G5 远程能力**：NFS/SMB `RestoreOps`、远端目标路径创建、远端副本源恢复。
3. **uid/gid 与 XMeta**：MetaCommon 增加 owner/group；按设计拆分 XMeta。
4. **聚合副本远端恢复/永久增量远端**：在远端执行克隆或流式合成。
5. **错误传播、panic 安全、有界并发、checksum/fsync**：H1-H5。
6. **文档更新**：fptcli flags、阶段顺序、增量链、repoclone 使用说明。

### 11.4 当前限制/已知未完成

- 普通永久增量当前仅支持本地 target（repoclone 为本地实现）。
- 远程（NFS/SMB）目标恢复仍使用 `LocalRestoreOps`，symlink/元数据会错误落到本地；G2/G3 未完成。
- 聚合副本恢复采用“存储控制文件回放 + 最新 Meta 重建 hardlink/mtime”，与“恢复时由 Scanner 生成四阶段控制文件”的表述存在实现差异；已按决策 1 的方案 B 实现内容/删除回放。
- XMeta 尚未拆分；uid/gid 尚未采集；文件安全描述符/ACL 在远端仍缺失。
- 阶段化调度器未完成，分片备份仍可能在每个 copy 子任务内重复执行阶段。

---

## 12. 第二轮执行进度（睡眠期间继续完成）

### 12.1 新增完成项

| 任务 | 状态 | 说明 |
|---|---|---|
| A1-A3 阶段化调度器 | 完成 | Backup 改为按 Copy → Delete → Hardlink → Mtime 全局调度；每个控制文件一个 subtask；删除/建链/修 mtime 不再在每个 copy 子任务内重复执行；聚合副本仅执行 Copy |
| 阶段门控 | 完成 | 普通副本按 `enable_delete/hardlink/mtime` 决定是否执行对应阶段；永久增量自动启用全部阶段 |
| uid/gid 元数据 | 完成 | `MetaCommon` 新增 uid/gid；本地 `fstat`、NFS `fstat` 填充；mtime 控制使用真实 uid/gid |
| 本地 owner 恢复 | 完成 | Copy 阶段 `lchown`；Mtime 阶段目录 `chown` |
| NFS 文件/目录元数据 | 完成 | NFS writer 的 `sattr3` 使用真实 mode/uid/gid/atime/mtime；NFS mtime 阶段设置目录 mode/uid/gid/atime/mtime |
| 远端目标恢复本地污染 | 修复 | `RestoreTask` 仅对本地目标 `create_dir_all`；NFS/SMB 恢复使用 no-op `RestoreOps`，不再把 symlink/元数据写到本地 CWD |
| 有界并发（AIO/恢复） | 完成 | 先获取 semaphore permit 再 spawn，任务数受并发上限约束，不再随文件数累积 JoinHandle |
| panic 安全 | 完成 | `TerminateGuard` 在 terminator 线程 drop 时设置完成标志，避免 panic 后轮询挂死 |
| 错误传播 | 部分完成 | 扫描 failed_files/dirs 直接导致备份失败；control/meta 打开失败计入 files_failed；本地 producer 失败计入失败 |
| 测试补充 | 完成 | 新增 `test_permanent_incremental.py`、`test_aggregated_chain_restore.py`、`test_restore_policy.py`；smoke 19 passed / 4 skipped |

### 12.2 验证

- `cargo check`：通过
- `cargo check --features nfs`：通过
- `cargo build --release`：通过
- `cargo test`：通过
- `pytest tests/smoke/`：19 passed, 4 skipped
- `cargo check --features smb`：因本机 rustc 1.88.0 低于 `smb 0.11.2` 要求的 1.89.0 而失败（环境限制，非本次代码问题）

### 12.3 仍受环境/规模限制的项

- **SMB feature 无法在本机编译验证**：需要 rustc >= 1.89。
- **远端副本作为恢复源（NFS/SMB）**：仍未实现 staging；当前会返回 Unsupported。
- **NFS/SMB 目标恢复的软链接**：当前使用 no-op RestoreOps，避免污染本地，但远端 symlink 不会创建。
- **XMeta 拆分**：未执行；uid/gid 暂直接扩展在 `MetaCommon` 中（需要后续格式版本化）。
- **Meta/Cache 版本头、checksum、fsync、resume**：未完成。
- **远端永久增量（克隆在远端执行）**：仅本地 target 支持；远端 target 会明确报错。
- **特殊文件 mknod/FIFO 策略**：仍未实现。

---

## 13. 第三轮执行进度：远端副本源（NFS）

### 13.1 已完成

- 新增 `src/nfs/download.rs`：通过 NFS READDIRPLUS + READ 递归下载整份副本到本地 staging。
- `RestorePrereqJob` 的 NFS 分支不再返回 `Unsupported`，而是：
  1. 在 `temp_base/RESTORE_<uuid>` 创建本地 staging；
  2. 调用 `download_tree()` 下载 manifest/D_REPO/M_REPO/C_REPO；
  3. 校验本地副本结构后继续常规恢复流程。
- 下载器支持：目录、普通文件、软链接、mode、路径穿越防护、分批 READ。
- `cargo check --features nfs` 通过。

### 13.2 说明与限制

- 当前采用“整副本下载到本地 staging”的正确性优先实现；大副本会占用与副本等量的本地临时空间，后续可优化为按需读取。
- 本机未配置 NFS server，因此该路径未做端到端运行验证，仅完成编译验证。
- SMB 副本源 staging 仍未实现（且本机 rustc 1.88 无法编译 smb 0.11.2）。

### 13.3 下一步

1. 在具备 NFS server 的环境执行远端副本源恢复的端到端测试。
2. 实现 SMB 副本源 staging（需 rustc >= 1.89）。
3. 优化远端 staging：只下载 M_REPO/C_REPO，D_REPO 按需读取。
4. XMeta/格式版本化、checksum/fsync、特殊文件策略。

---

## 14. 第四轮执行进度：特殊文件与 NFS 下载健壮性

### 14.1 已完成

- `FileMeta` 新增 `rdev`，用于字符/块设备重建。
- 新增文件类型判断：`is_regular_mode` / `is_special_mode`。
- 本地 Copy 阶段：
  - 普通文件：拷贝内容；
  - 软链接：创建 symlink；
  - FIFO/socket/char/block：调用 `mknod` 重建节点，不再 `File::open`（修复 FIFO 挂起风险）；
  - 之后应用 mode/owner/times/xattr/ACL。
- 本地 Restore 阶段：特殊文件直接重建节点，不读取内容。
- AIO（NFS/SMB 目标）备份：遇到特殊文件明确跳过并记录 debug，不再尝试读取（避免远端传输层阻塞）。
- NFS 下载器：跳过特殊文件内容读取，避免 READ FIFO/设备失败。
- 新增 `tests/smoke/test_special_files.py`：FIFO + Unix socket 备份/恢复/fsdiff 通过。

### 14.2 验证

- `cargo check` / `cargo check --features nfs`：通过
- `cargo build --release`：通过
- `pytest tests/smoke/`：20 passed, 4 skipped
- 手工验证 FIFO/socket：备份与恢复后类型正确，`fsdiff` 一致，无挂起。

### 14.3 注意

- `FileMeta` 新增 `rdev`，元数据格式再次变化；在加入格式版本头/兼容读取前，旧副本与新二进制不兼容。
- 远端普通副本目前仍不创建特殊文件（需 NFS/SMB mknod 等价能力）；聚合副本按设计不创建。

---

## 15. 第五轮执行进度：Meta/Cache 文件格式版本化

### 15.1 已完成

- 新增 `src/scanner/metadata/format.rs`，定义 16 字节格式头：
  - `[magic: 8][version: u32 LE][header_size: u32 LE]`
  - Meta magic：`FPTMETA\0`；Cache magic：`FPTCACH\0`；当前版本 `1`。
- `MetaFileWriter::open`：
  - 新文件自动写头；
  - 已存在文件校验 magic/version；
  - 修复了原实现 offset 固定为 0 的问题，现在从真实文件长度继续追加；
  - 旧无头文件仍按 legacy（数据从 0 开始）读取/追加。
- `MetaFileReader::new`：检测并校验版本头；offset 仍为绝对文件偏移，无需额外转换。
- `BinObjectSeqWriter::open`：
  - 新 cache 文件写头；
  - 计算 index 时扣除 header 长度；
  - 旧无头 cache 文件兼容。
- `BinObjectRandomReader::open`：
  - 检测头并计算 data_offset/data_size；
  - `read_object` 使用 `data_offset + index * SIZE`；
  - `total_count` 基于 data_size。
- 新增单元测试：头写入/读取、legacy 无头文件识别。

### 15.2 验证

- `cargo test --lib format`：2 passed
- `cargo test`：全部通过
- `cargo check` / `cargo check --features nfs`：通过
- `cargo build --release`：通过
- `pytest tests/smoke/`：20 passed, 4 skipped

### 15.3 说明

- 旧副本（无头）仍可读；但由于此前已向 `MetaCommon` 增加 uid/gid、向 `FileMeta` 增加 rdev，**旧版本元数据 payload 的 bincode 布局仍不兼容**。版本头只能防止未来格式误读，不能自动迁移旧 payload。
- 若需要真正跨版本读取，需要引入 XMeta/字段级版本或迁移工具。

---

## 16. 第六轮执行进度：SMB 副本源 staging + 全特性编译

### 16.1 环境
- 安装 `rustup toolchain 1.89.0`，用于满足 `smb 0.11.2` 的最低 rustc 要求。
- `cargo +1.89.0 check --all-features` 通过。
- 默认工具链 1.88 仍可用于默认/NFS feature。

### 16.2 已完成
- 新增 `src/smb/download.rs`：
  - 使用 `SmbScanner` 枚举远端副本；
  - 通过 SMB `create_file` + `read_block` 下载普通文件；
  - 支持目录、普通文件、软链接、mode、路径穿越防护、分块读取；
  - 跳过特殊文件内容读取。
- `RestorePrereqJob` 的 SMB 分支不再返回 `Unsupported`：
  1. 在 `temp_base/RESTORE_<uuid>` 创建本地 staging；
  2. 调用 `download_tree()` 下载 manifest/D_REPO/M_REPO/C_REPO；
  3. 校验本地结构后继续恢复。
- 至此，NFS 与 SMB 作为“副本源”的 staging 均已实现（SMB 需 rustc >= 1.89）。

### 16.3 验证
- `cargo check`：通过
- `cargo check --features nfs`：通过
- `cargo +1.89.0 check --features smb`：通过
- `cargo +1.89.0 check --all-features`：通过
- `pytest tests/smoke/`：20 passed, 4 skipped（本机无 NFS/SMB server，远端路径未端到端运行）

### 16.4 说明
- SMB/NFS 远端 staging 都是“整副本下载”，大副本会占用等量本地临时空间；后续可优化为只下载 M/C，D_REPO 按需读取。
- 远端 symlink 恢复仍未在 NFS/SMB 目标端实现（当前 no-op，避免本地污染）。

---

## 17. 第七轮执行进度：NFS 远端 symlink 恢复

### 17.1 已完成
- 新增 `src/nfs/backup/restore_ops.rs`：
  - 实现 `RestoreOps::create_symlink`，通过 NFS `SYMLINK3` RPC 在目标端创建软链接；
  - 使用 `get_or_create_dir` 复用/创建父目录句柄；
  - 使用 `block_in_place + Handle::block_on` 在同步 trait 方法中安全调用异步 NFS 客户端（恢复 copy 阶段运行在 multi-thread runtime）。
- `run_restore_copy_phase` 的 NFS 分支改为传入 `NfsRestoreOps`（不再是 `NoopRestoreOps`）。
- NFS 目标恢复时 symlink 不再被静默丢弃，也不会污染本地 CWD。

### 17.2 验证
- `cargo check --features nfs`：通过
- `cargo +1.89.0 check --all-features`：通过
- `cargo check`：通过
- 本机无 NFS server，symlink 远端创建未做端到端运行验证。

### 17.3 说明
- SMB 目标端的 symlink 仍为 no-op：SMB reparse point/symlink 语义与 NFS 不同，需要单独设计。
- 远端目标目录元数据：NFS 通过 writer setattr + mtime 阶段；SMB 仅支持其原生属性范围。

---

## 18. 第八轮执行进度：数据落盘与持久化

### 18.1 已完成
- 新增 `--sync`（backup / restore）：
  - 本地 Copy 阶段每个文件 `flush` 后执行 `sync_data()`；
  - 本地 Restore 阶段每个文件完成后 `sync_all()`；
  - manifest.json 写入后 `sync_all()`。
- 配置链路：CLI → BackupJobConfig/RestoreJobConfig → SubtaskConfig → BackupOption/RestoreOption。
- fptserver 的 BackupTaskSpec/RestoreTaskSpec 增加 `sync` 字段。
- 默认关闭，保持原有吞吐；需要掉电安全时显式 `--sync`。

### 18.2 验证
- `cargo check`：通过
- `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工 `backup --sync` + `restore --sync`：通过
- `pytest tests/smoke/`：20 passed, 4 skipped

### 18.3 说明
- 当前 fsync 只覆盖本地目标；NFS/SMB 目标的持久化依赖服务端语义。
- 未实现内容 checksum 校验；如需完整校验仍使用 `fsdiff` 或在后续加入 `--verify`。

---

## 19. 第九轮执行进度：备份内容校验（--verify）

### 19.1 已完成
- 新增 `src/backup/verify.rs`：
  - 读取所有 CopyControl；
  - 对每个文件计算源端 SHA-256；
  - 通过 `LocalRepoRestoreSource` 读取目标端内容（自动处理普通文件与聚合 blob）；
  - 比较摘要并统计 mismatch。
- `fptcli backup --verify` 与 fptserver `verify` 字段接入。
- 校验范围：
  - local source + local target；
  - 普通全量、普通永久增量；
  - 聚合全量（小文件从 blob 读回校验）。
- 明确拒绝：远程 source/target、聚合增量（仅含 delta）。
- 新增 `tests/smoke/test_verify.py`（普通+聚合全量成功、聚合增量拒绝）。

### 19.2 验证
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工：common `--verify`、aggregated full `--verify` 通过；aggregated incremental `--verify` 按预期失败
- `pytest tests/smoke/`：22 passed, 4 skipped

### 19.3 说明
- 校验会重新读取源端和目标端，成本约等于一次全量读；按需使用。
- 远程 source/target 的校验需要后续基于 NFS/SMB 读取实现。

---

## 20. 第十轮执行进度：增量 Diff 哈希优化

### 20.1 已完成
- `FileCacheEntry::from(FileMeta)` 与 `DirCacheEntry::from(DirMeta)` 在计算 diff hash 前将 `atime` 归零。
- 原因：读取文件/目录（包括备份自身读取、扫描 readdir）会更新 atime，原实现会把仅 atime 变化的条目误判为 modified，导致增量备份重复拷贝数据。
- 新增单元测试：
  - `file_hash_ignores_atime`
  - `dir_hash_ignores_atime`

### 20.2 验证
- `cargo test --lib filecache`：2 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `pytest tests/smoke/`：22 passed, 4 skipped

### 20.3 说明
- hash 仍包含 mtime/ctime/mode/uid/gid/links/xattr/ACL/symlink 等会影响恢复结果的字段。
- 这是兼容性变更（cache hash 计算变化），新扫描会生成新的 hash；旧 cache 与新的 diff 不应混用。

---

## 21. 第十一轮执行进度：XMeta 拆分

### 21.1 已完成
- 新增 `XMeta` 结构，承载变长字段：
  - name、path、security_descriptor、posix ACL、symlink target、xattributes。
- `FileMeta` / `DirMeta` 增加 `xmeta: Option<(u32,u32)>` 定位器。
- 写入路径：
  1. `MetaRepoWriter` 将 FileMeta/DirMeta 拆成固定记录 + XMeta；
  2. 先写 XMeta 记录（TAG_XMETA=3）；
  3. 固定记录中保存 XMeta locator；
  4. 两条记录写入同一个 meta 文件，locator 指向固定记录。
- 读取路径：
  - `MetaRepoReader::get_fmeta/get_dmeta` 读取固定记录后自动按 locator 拉取 XMeta 并 rehydrate；
  - 旧格式（无 XMeta、字段内联）仍可直接读取。
- `metainspect` 已适配：
  - 跳过 Meta/Cache 16 字节格式头；
  - 支持 TAG_XMETA 展示。
- 新增 `XMeta` 导出。

### 21.2 验证
- `cargo test`：40 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- `pytest tests/smoke/`：22 passed, 4 skipped
- 手工 `metainspect --meta/--dcache/--fcache`：可正常读取新格式。

### 21.3 说明
- 固定记录中的 name/path/ACL 等字段会写为空/None，实际数据在 XMeta。
- 由于 MetaCommon/FileMeta 仍保留这些字段用于内存 API，bincode 固定记录虽然变长字段被清空，但结构体本身仍包含 Option<String> 字段；严格意义上的“定长记录”还需要后续把 XMeta 引用从结构体序列化中进一步收紧。
- 旧副本仍可读；新副本需要新版本二进制。

---

## 22. 第十二轮执行进度：真正定长 Meta 记录

### 22.1 已完成
- 新增序列化专用结构：
  - `FixedFileMeta`：id/mode/uid/gid/attr/times/devno/size/rdev/links/xmeta locator；
  - `FixedDirMeta`：id/mode/uid/gid/attr/times/devno/xmeta locator。
- 新增 tag：
  - `TAG_FILE_FIXED=4`、`TAG_DIR_FIXED=5`，与旧 `TAG_FILE/TAG_DIR` 区分。
- `XMeta` 新增 `sparse_range`，将稀疏信息也移出定长记录。
- 写入：
  - `MetaRepoWriter` 写 XMeta 后，写入 `FixedFileMeta/FixedDirMeta`；
  - 不再把含 Option/String 的完整结构写入固定记录。
- 读取：
  - `MetaRepoReader` 同时支持旧 `TAG_FILE/TAG_DIR` 与新的固定记录；
  - 新记录 `into_full()` 后按 XMeta locator rehydrate。
- `metainspect` 支持新 tag，并将固定记录还原展示。

### 22.2 验证
- `cargo test`：40 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- `pytest tests/smoke/`：22 passed, 4 skipped
- 手工验证：普通备份/恢复、硬链接、metainspect、fsdiff 均正常
- 手工 metainspect 可见 `file_meta/dir_meta` 固定记录与 `xmeta` 分离

### 22.3 说明
- 旧副本（内联元数据）仍可读；新副本使用固定记录 + XMeta。
- 固定记录目前仍通过 bincode 序列化，但字段均为定长标量/定长 Option，记录长度稳定。
- 后续可进一步去掉 bincode 头部/长度开销，改为手写紧凑定长编码。

---

## 23. 第十三轮执行进度：手写定长 Meta 编码

### 23.1 已完成
- `FixedFileMeta` 与 `FixedDirMeta` 不再使用 bincode，改为手写固定布局：
  - File：`id u64 + 7×u32(mode/uid/gid/attr/atime/ctime/mtime) + devno u64 + size u64 + rdev u64 + links u64 + xmeta_fid u32 + xmeta_offset u32`，共 76 字节；
  - Dir：`id u64 + 7×u32 + devno u64 + xmeta_fid u32 + xmeta_offset u32`，共 52 字节。
- `xmeta=None` 使用 `fid=u32::MAX` 哨兵，避免 Option 编码开销。
- `MetaFileWriter` 直接写手写编码字节；`MetaFileReader` 直接按固定长度 decode。
- `metainspect` 同步改为 decode 手写编码。
- 新增固定布局 roundtrip 单元测试。

### 23.2 验证
- `cargo test`：42 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- `pytest tests/smoke/`：22 passed, 4 skipped
- 手工 metainspect：固定记录与 XMeta 正常展示

### 23.3 说明
- 记录外层仍是 `[tag u8][len u32][payload]` TLV；固定记录 payload 已定长。
- 旧 bincode 定长记录（tag 4/5 的上一版）不兼容本版手写编码；由于格式头版本仍为 1，升级时需重建副本或后续提升版本号并兼容旧 payload。

---

## 24. 第十四轮执行进度：恢复内容校验（restore --verify）

### 24.1 已完成
- `src/backup/verify.rs` 新增 `verify_restore`：
  - 从副本读取期望内容（普通文件或聚合 blob）；
  - 读取恢复目标实际文件并计算 SHA-256；
  - 支持 symlink/special file 检查。
- `fptcli restore --verify` 与 fptserver `verify` 字段接入。
- 支持：
  - local restore target；
  - 普通全量/合成全量副本；
  - 聚合全量副本；
  - 远端副本源（已 staging 到本地后可校验）。
- 明确拒绝：
  - 非本地恢复目标；
  - `copy_type=inc` 的增量副本（控制文件只描述 delta）。
- 新增 `test_verify.py::test_restore_verify`。

### 24.2 验证
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工 restore --verify：通过
- `pytest tests/smoke/`：23 passed, 4 skipped

### 24.3 说明
- 校验成本约等于一次完整读；按需使用。
- 增量链恢复的校验需要按链解析期望内容，暂未实现。

---

## 25. 第十五轮执行进度：增量链恢复校验

### 25.1 已完成
- `verify_restore` 改为链式校验：
  - 从链上最新副本的完整 Meta 生成全量验证计划（不再依赖 delta 控制文件）；
  - 期望数据通过 `ChainSource` 从最新副本向最旧副本回溯查找；
  - 支持聚合全量、聚合增量链、普通永久增量合成副本。
- `RestoreJob` 在普通/聚合链两条路径都执行 `--verify`。
- 远端副本源 + 多级链的校验暂不支持（需先 staging 整条链），会明确报错。
- 新增测试：
  - `test_restore_verify_incremental_chain`
  - `test_restore_verify_permanent_incremental`

### 25.2 验证
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工：聚合增量链 restore --verify、普通永久增量 restore --verify 均通过
- `pytest tests/smoke/`：25 passed, 4 skipped

### 25.3 说明
- `ChainSource` 通过“逐个副本尝试读取”实现；若最新副本存在真实 I/O 错误，会继续尝试旧副本，最终若都不成功则报错。
- 目前的链校验仍要求副本已可本地访问（本地源或已 staging 的远端源）。

---

## 26. 第十六轮执行进度：远端增量链 staging

### 26.1 已完成
- Manifest 新增 `chain_copies: Vec<String>`（与 `chain` 一一对应的副本目录名，oldest→current）。
- 生成链时：
  - 继承 base manifest 的 `chain_copies`；
  - 追加当前 COPY 目录名。
- 恢复远端副本链时：
  - `RestorePrereqJob` 先 staging 当前副本；
  - `stage_remote_chain` 再把所有祖先副本 staging 到同一父目录下的 `CHAIN_<uuid>/COPY_*`；
  - 通过 `sibling_sub_path` 从当前远端位置推导祖先副本位置（NFS/SMB）；
  - 若 manifest 缺少 `chain_copies`，给出明确错误（需重建增量副本）。
- 聚合恢复分支改为始终基于本地 staging 路径解析链，不再限制 copy_source 必须是 Local。
- 远端链的 `restore --verify` 也随 staging 一起可用。

### 26.2 验证
- `cargo check` / `cargo check --features nfs`：通过
- `cargo +1.89.0 check --features smb` / `--all-features`：通过
- `cargo build --release`：通过
- 手工验证：聚合 full → 聚合 inc → `restore --verify` 通过，manifest 包含 `chain_copies`，fsdiff 一致
- `pytest tests/smoke/`：25 passed, 4 skipped

### 26.3 说明
- 远端链 staging 仍是整副本下载，会占用整条链等量的本地临时空间。
- 旧版本产生的远端链 manifest 没有 `chain_copies`，需要重新创建增量副本或手工迁移。

---

## 27. 第十七轮执行进度：增量 Diff 流式化

### 27.1 已完成
- Scanner 的 dcache 写入改为**按 writer shard 缓冲 + 按 inode 排序后落盘**。
- `IncrementalDiff` 不再一次性加载全部 dcache：
  - 新增 `DirMerger`：对有序 dcache shard 文件做 k-way merge（BinaryHeap）；
  - `DirDiffSource`：优先流式 merge；对旧的无序 dcache 自动回退到“按仓库加载并排序”以保证兼容；
  - 目录 diff 改为双指针流式合并。
- 文件级仍按目录加载 fcache（内存受单目录文件数限制）。
- 测试增强：`test_incremental.py` 使用 `writers=4` 覆盖多 shard 排序/merge。

### 27.2 验证
- `cargo test`：42 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工多 shard 增量：4 个 dcache shard 均有序，diff/backup/fsdiff 一致
- 手工 legacy 无序 dcache：自动回退，diff/backup/fsdiff 一致
- `pytest tests/smoke/`：25 passed, 4 skipped

### 27.3 说明
- 新扫描的 dcache shard 有序；旧副本无序时仍可工作但会退化为内存排序。
- dcache 排序目前是每个 writer shard 内存缓冲；极端目录数下仍可继续做外部排序/分块排序。

---

## 28. 第十八轮执行进度：dcache 外部排序

### 28.1 已完成
- Scanner 的 dcache 写入改为外部排序：
  - 每个 writer shard 在内存中累积到阈值后排序并落到临时 chunk；
  - 阈值默认 1,000,000 条（约 32MB），可通过 `FPT_DCACHE_SORT_CHUNK` 覆盖；
  - 线程结束时将所有 chunk 做 k-way merge，写出有序的 `dcache_<shard>.dat`；
  - 临时 chunk 写入 `.<name>.tmp`（非 `dcache_` 前缀），完成后删除。
- 小幅内存峰值：`chunk_entries × 32B` / writer shard，而不是全部目录。
- 增量 diff 继续使用 §27 的流式 merge。

### 28.2 验证
- `cargo test`：42 passed
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo build --release`：通过
- 手工设置 `FPT_DCACHE_SORT_CHUNK=2` 强制多 chunk、多 writer 增量：diff/backup/fsdiff 一致
- `pytest tests/smoke/`：25 passed, 4 skipped

### 28.3 说明
- 外部排序目前按 writer shard 独立进行，最终每个 shard 文件有序。
- 极端情况下 chunk 文件数量 = 目录数 / 阈值；合并阶段使用 BinaryHeap，内存受 shard 数影响。

---

## 29. 第十九轮执行进度：SMB symlink 恢复

### 29.1 已完成
- 新增 `src/smb/backup/restore_ops.rs`：
  - 实现 `RestoreOps::create_symlink`；
  - 在 SMB 目标端创建一个空文件，并附加 `IO_REPARSE_TAG_SYMLINK` reparse point；
  - 手写 reparse payload：SubstituteName/PrintName 偏移、长度、relative/absolute flags、UTF-16LE 路径；
  - 自动创建父目录、删除已有路径后重建。
- `run_restore_copy_phase` 的 SMB 分支改为传入 `SmbRestoreOps`，不再使用 no-op。
- 新增单元测试校验 reparse payload 的偏移/长度/flags。

### 29.2 验证
- `cargo check`：通过
- `cargo +1.89.0 check --features smb`：通过
- `cargo +1.89.0 check --all-features`：通过
- `cargo +1.89.0 test --features smb --lib reparse_data`：1 passed
- `cargo build --release`：通过
- `pytest tests/smoke/`：25 passed, 4 skipped
- 本机无 SMB server，实际 reparse point 创建未做端到端验证。

### 29.3 说明
- SMB symlink 依赖服务端对 `FSCTL_SET_REPARSE_POINT`/`IO_REPARSE_TAG_SYMLINK` 的支持；Samba/Windows 行为可能不同。
- 绝对目标使用 absolute flag，相对目标使用 relative flag；路径暂不添加 `\??\` 前缀，若目标为 Windows 绝对路径可能需要服务端适配。

---

## 30. 第二十轮执行进度：真实 NFS/SMB 验证、按需 staging、格式版本、错误与续跑

### 30.1 真实 NFS/SMB 验证（1）
- 使用本机 NFSv4（`/mnt/nfs`）与 SMB/CIFS（`/mnt/smb`）完成 3×3 transport matrix。
- 测试改为远端恢复目标使用 URL，覆盖：
  - NFS/SMB 作为 backup target；
  - NFS/SMB 作为 restore copy source（staging）；
  - NFS/SMB 作为 restore target；
  - SMB symlink reparse 恢复；
  - NFS SYMLINK3 恢复。
- 修复：NFS 多 subtask 并发时连接数放大导致挂起；按 `jobs` 缩放每个 subtask 的 NFS 连接数。
- 结果：transport matrix 9/9 通过；smoke 全量 33 passed（含远端）。

### 30.2 按需 staging（3）
- NFS/SMB 下载器增加 `DownloadScope::{Full, MetadataOnly}`。
- 恢复远端 **普通全量副本**（非聚合、单副本链）时：
  - 只下载 manifest/M_REPO/C_REPO；
  - D_REPO 数据通过新增 `RestoreSource::Nfs/Smb` 按需远程读取；
  - 远端源连接数同样按 `jobs` 缩放；
  - `--verify` 会强制完整 staging，保证校验可用。
- 聚合副本、增量链仍使用完整 staging（后续可继续按需化）。

### 30.3 格式版本（5/6）
- `FORMAT_VERSION` 提升为 `2`。
- 旧版本副本不再保证可读；按“未发行状态直接覆盖”处理。
- Meta 固定记录 + XMeta 手写编码成为唯一写入格式。

### 30.4 错误传播与续跑（9/10）
- `spawn_backup` 失败会计入 `files_failed`，不再静默成功。
- Restore 硬失败会计入 `files_failed`，由 subtask 返回 PartialFailure。
- 新增扫描状态：`SCAN_<uuid>.RUNNING/DONE`。
- 新增 `--resume <COPY_DIR>`：
  - 复用已有 COPY；
  - 要求 `SCAN_<uuid>.DONE` 存在，否则拒绝；
  - 已完成的 phase subtask 通过 `CTRL_<phase>_<control>.DONE` 跳过；
  - 适用于 copy/post-copy 阶段中断后的恢复。
- 恢复完成后清理远端 staging（`RESTORE_*` / `CHAIN_*`）与 `RESTORE_PLAN_*`。

### 30.5 验证
- `cargo test`：42 passed
- `cargo +1.89.0 check --all-features`：通过
- `cargo +1.89.0 build --release --features nfs,smb`：通过
- `pytest tests/smoke/`（含真实 NFS/SMB）：33 passed, 4 skipped
- 新增 `test_resume.py`；transport matrix 现在校验 symlink。

---

## 31. 第二十一轮执行进度：聚合/链按需 staging、续跑、远端验证与文档

### 31.1 聚合/增链按需 staging（1）
- NFS/SMB 下载器新增 `DownloadScope::MetadataAndIndexes`：
  - 不传输 D_REPO blob/普通数据；
  - 只下载 `AGGREGATE_INDEX.bidx` / `AGGREGATE_IDX.sqlite` 等索引文件；
  - 下载扫描时启用 hidden，确保 `.AGGR`/`.AGGR_DIR` 被遍历。
- 新增 `RemoteRepoRestoreSource`：
  - 本地索引 + 远程 blob/文件按需读取；
  - 支持 Shard/DirLevel 两种聚合布局；
  - blob slice 读取使用合成 meta size，避免 NFS 读取长度错误；
  - 链式 `RestoreChain` 按 newest→oldest 查找，失败时保留原始路径避免重复前缀。
- 远端普通全量、聚合全量、聚合增量链均可 metadata+index-only staging。
- 修复 SMB 下载未包含 `.AGGR` 的问题（hidden 扫描）。
- 实测：
  - NFS 聚合 full → inc → 恢复 INC：fsdiff 一致；
  - SMB 聚合 full → inc → 恢复 INC：fsdiff 一致；
  - 链 staging 目录只包含 M/C/manifest/index，无 blob。

### 31.2 续跑与错误（5/6）
- 新增 `--resume <COPY_DIR>`：
  - 复用已有 COPY；
  - 要求 `SCAN_<uuid>.DONE`；
  - 通过 `CTRL_<phase>_<control>.DONE` 跳过已完成阶段；
  - 扫描完成状态 `SCAN_*.RUNNING/DONE` 落地。
- `spawn_backup` / restore 硬错误计入 files_failed。
- 恢复完成后清理远端 staging 与 RESTORE_PLAN；`FPT_KEEP_TEMP=1` 可保留用于调试。

### 31.3 远端验证（2）
- `restore --verify` 在远端副本源场景下会强制 full staging 后校验，已实测 NFS 远端源通过。
- `backup --verify` 仍只支持 local source + local target（远程 backup 校验未实现）。

### 31.4 格式与文档（10/12）
- `FORMAT_VERSION=2`；旧副本不再兼容（按未发行状态处理）。
- `docs/docs/reference/fptcli.md` 已补充 scan options、permanent incremental、`--sync`、`--verify`、`--resume`。
- 本轮新增行为已记录到本文件。

### 31.5 验证
- `cargo test --lib`：42 passed
- `cargo +1.89.0 check --all-features`：通过
- `cargo +1.89.0 build --release --features nfs,smb`：通过
- `pytest tests/smoke/`（真实 NFS/SMB）：34 passed, 4 skipped
- 手工 NFS/SMB 聚合链 on-demand 恢复：fsdiff 一致，staging 无 blob。

---

## 32. 第二十二轮补充：聚合/链按需 staging 与远端 backup verify

### 32.1 聚合/链按需 staging 完成
- `DownloadScope::MetadataAndIndexes` 已接入 NFS/SMB 下载器与 prereq。
- 下载扫描强制 `scan_hidden(true)`，修复 SMB 不遍历 `.AGGR` 导致索引缺失。
- `RemoteRepoRestoreSource` + `RestoreChain`：
  - 本地索引 + 远程 blob 按需读取；
  - 修复链式回退时 `D_REPO/D_REPO` 重复前缀；
  - 修复 NFS blob slice 读取使用错误 meta.size 导致的挂起/短读。
- 远端普通全量、聚合全量、聚合增量链均只需 metadata+index staging（无 blob 下载）。
- 实测 NFS/SMB 聚合 full → inc → 恢复 INC，fsdiff 一致。

### 32.2 远端 backup `--verify`
- `backup --verify` 现支持 **local source + remote target**：
  - post-job 后把远端 COPY 下载到本地临时目录；
  - 使用 `verify_backup` 做 SHA-256 校验；
  - 校验完成后清理临时目录。
- 仍不支持 remote source（需要先下载生产端数据）。
- 实测 NFS/SMB 远端 target：`Verification passed`。

### 32.3 验证
- `cargo test --lib`：42 passed
- `cargo +1.89.0 check --all-features`：通过
- `cargo +1.89.0 build --release --features nfs,smb`：通过
- `pytest tests/smoke/`：
  - transport matrix + resume + aggregate chain + verify：16 passed
  - 其余本地 smoke：25 passed, 4 skipped
- 手工 NFS/SMB 聚合链 on-demand：fsdiff 一致。

### 32.4 剩余
- remote source 的 backup verify；
- 聚合/链 on-demand staging 的端到端自动化测试（当前为手工验证）；
- 文档架构页对 on-demand staging / FORMAT_VERSION=2 的同步。

---

## 33. 第二十三轮执行进度：远端特殊文件、SMB 兼容、错误返回、staging 清理、ACL 降级

### 33.1 远端特殊文件（3）
- 远端普通副本备份遇到 FIFO/socket/device：
  - `execute_async_file_plan` 不再静默跳过；
  - 记录 failure log（`special_file`）并计入 `files_failed`，使备份明确失败。
- 聚合副本仍跳过特殊文件（按设计不创建）。
- 远端恢复目标（NFS/SMB）遇到特殊文件：
  - 无法 mknod 时记录 error 并计入 `files_failed`，subtask 明确失败；
  - 本地目标仍用 mknod 重建。
- 实测：NFS 普通备份含 FIFO → 失败并生成 `*_FAILURE.json`；SMB 聚合备份 → 跳过并成功。

### 33.2 SMB symlink/Windows 兼容（4）
- `reparse_data` 区分绝对/相对目标：
  - Windows 绝对路径（`C:\...`）SubstituteName 自动加 `\??\` 前缀并统一反斜杠；
  - PrintName 保持原始路径；
  - UNC/相对路径保持原有语义。
- 新增绝对 Windows 路径编码单测。
- Linux SMB server 已验证 reparse 创建；Windows 服务端仍需实机验证。

### 33.3 AIO pipeline 错误返回（7）
- 通用 `run_copy_pipeline` 与 SMB 专用 pipeline：
  - producer panic、mkdir/copy task panic 均计入 `files_failed`；
  - 不再只记录日志。
- 结合控制文件/元数据预检，subtask 会明确失败。

### 33.4 备份远端 staging 清理（8）
- 远端 target 备份成功后自动删除本地 `COPY_*` staging（M/C/D 本地临时目录）；
- `FPT_KEEP_TEMP=1` 可保留用于调试；
- 失败时保留 staging 便于排查。

### 33.5 ACL/xattr 错误降级（9）
- `restore_common_metadata` 对 symlink 跳过 xattr/ACL；
- xattr/ACL 设置失败按错误类型降级：
  - “not supported/operation not permitted” → debug；
  - 其它 → warn。
- CIFS 挂载恢复时不再刷大量 ERROR 日志。

### 33.6 验证
- `cargo check` / `cargo +1.89.0 check --all-features`：通过
- `cargo +1.89.0 build --release --features nfs,smb`：通过
- `pytest tests/smoke/`（真实 NFS/SMB）：34 passed, 4 skipped
- 手工验证：
  - 远端普通备份含 FIFO → 明确失败 + failure log；
  - 聚合远端备份含 FIFO → 跳过成功；
  - 远端恢复目标特殊文件 → 明确失败、无挂起；
  - CIFS 本地恢复 ACL 不支持 → 不再输出 ERROR；
  - 远端备份成功后本地 staging 已清理。
