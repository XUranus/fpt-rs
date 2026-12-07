# FPT 5 GiB 混合文件集备份/恢复性能报告

- 日期：2026-12-06
- 主机：`Tardis`，Intel i7-8550U（4C/8T），15 GiB RAM
- 内核：Linux 7.3.6-arch1-1
- 二进制：`target/release`，features `nfs,smb`，基于提交 `5e76c8c1` 加本次性能修复
- 基准脚本：`tests/perf/bench_matrix.py`
- 原始结果：`tests/perf/results/raw/*.jsonl`

## 1. 数据集与测试方法

数据集固定为 5 GiB 混合文件集：

| 文件大小 | 文件数 | 数据量 |
|---|---:|---:|
| 4 KiB | 50,000 | 约 122.7 MiB |
| 256 KiB | 5,000 | 约 1.22 GiB |
| 1 MiB | 3,600 | 约 3.52 GiB |
| 合计 | 58,600 | 4.86 GiB（5,214,222,100 bytes） |

备份格式：

- `common`：普通格式，逐文件写入。
- `aggregated`：聚合格式，`--threshold 1024` KiB，`--blob-size 4` MiB，`shard` 布局。

并发与 IO：

- `jobs=8`，`workers=8`，`buffer-size=1024` KiB
- NFS `nfs-connections=32`，SMB `smb-connections=4`，SMB copy tasks 使用自动值
- qcow2：ProtectServer embedded FSM，`qcow2` 镜像，`xfs`，`image-access=local`，镜像 80 GiB

测量内容：

- 备份：源数据位置 → 目标副本位置，包含扫描、复制、manifest 等完整流程。
- 恢复：副本位置 → 恢复目标，使用 `replace`，开启 `hardlinks` 和 `mtime`。
- 吞吐按数据集逻辑字节数 / 墙钟时间计算，包含阶段开销，不是纯磁盘吞吐。
- 单次运行，未做多轮取中位数；本机 page cache 会有明显冷热差异。

测试拓扑：

- Local：`/opt/fpt_test_data`
- NFS：`127.0.0.1:/opt/dataset`，挂载 `/mnt/nfs`，NFSv4.2
- SMB：`//127.0.0.1/dataset`，挂载 `/mnt/smb`，SMB 3.1.1
- qcow2：`fpt-server-test` 特权容器 + `qemu-nbd` + XFS

## 2. 目录存储：备份结果

### 2.1 普通格式（common）

| 源 → 目标 | 耗时 | 吞吐 | 文件/s | 覆盖率 |
|---|---:|---:|---:|---|
| local → local（冷） | 12.19 s | 407.8 MiB/s | 4,805.7 | 完成 |
| local → local（热） | 8.15 s | 610.4 MiB/s | 7,193.2 | 完成 |
| local → NFS | 82.77 s | 60.1 MiB/s | 708.0 | 完成 |
| local → SMB | 700.86 s | 7.1 MiB/s | 83.6 | 完成 |
| NFS → local | 30.58 s | 162.6 MiB/s | 1,916.4 | 完成 |
| NFS → NFS | 126.25 s | 39.4 MiB/s | 464.2 | 完成 |
| SMB → local | 234.72 s | 21.2 MiB/s | 249.7 | 完成（SMB2 compound） |
| NFS → SMB | — | — | — | 未完成 |
| SMB → NFS | — | — | — | 未完成 |
| SMB → SMB | — | — | — | 未完成 |

### 2.2 聚合格式（aggregated）

| 源 → 目标 | 耗时 | 吞吐 | 文件/s | 覆盖率 |
|---|---:|---:|---:|---|
| local → local（冷） | 40.62 s | 122.4 MiB/s | 1,442.5 | 完成 |
| local → local（热） | 6.72 s | 740.2 MiB/s | 8,723.0 | 完成 |
| local → NFS | 46.22 s | 107.6 MiB/s | 1,267.7 | 完成 |
| local → SMB | 42.59 s | 116.8 MiB/s | 1,375.9 | 完成 |
| NFS → local | 28.08 s | 177.1 MiB/s | 2,087.2 | 完成 |
| NFS → NFS | 60.71 s | 81.9 MiB/s | 965.3 | 完成 |
| SMB → local | 209.26 s | 23.8 MiB/s | 280.0 | 完成（SMB2 compound） |
| NFS → SMB | — | — | — | 未完成 |
| SMB → NFS | — | — | — | 未完成 |
| SMB → SMB | — | — | — | 未完成 |

## 3. 目录存储：恢复结果

| 副本位置 → 恢复目标 | 格式 | 耗时 | 吞吐 | 文件/s |
|---|---|---:|---:|---:|
| local → local | common | 32.74 s | 151.9 MiB/s | 1,789.7 |
| local → NFS | common | 72.26 s | 68.8 MiB/s | 811.0 |
| local → SMB | common | 210.80 s | 23.6 MiB/s | 278.0 |
| NFS → local | common | 18.93 s | 262.7 MiB/s | 3,095.9 |
| NFS → NFS | common | 45.34 s | 109.7 MiB/s | 1,292.3 |
| SMB → local | common | 83.55 s | 59.5 MiB/s | 701.4 |
| local → local | aggregated | 16.79 s | 296.2 MiB/s | 3,490.5 |
| local → NFS | aggregated | 101.28 s | 49.1 MiB/s | 578.6 |
| local → SMB | aggregated | 211.50 s | 23.5 MiB/s | 277.1 |
| NFS → local | aggregated | 20.85 s | 238.5 MiB/s | 2,810.4 |
| NFS → NFS | aggregated | 43.47 s | 114.4 MiB/s | 1,348.1 |
| SMB → local | aggregated | 107.78 s | 46.1 MiB/s | 543.7 |

## 4. qcow2 存储结果

qcow2 通过 ProtectServer embedded FSM 分配卷，容器内 `qemu-nbd` + XFS，副本位于 qcow2 卷内。

### 4.1 备份

| 源 → 存储 | 格式 | 耗时 | 吞吐 | 文件/s |
|---|---|---:|---:|---:|
| local → qcow2 | common | 24.27 s | 204.8 MiB/s | 2,414.0 |
| NFS → qcow2 | common | 48.19 s | 103.2 MiB/s | 1,215.9 |
| local → qcow2 | aggregated | 53.47 s | 93.0 MiB/s | 1,095.9 |
| NFS → qcow2 | aggregated | 50.62 s | 98.2 MiB/s | 1,157.7 |

### 4.2 恢复

| qcow2 副本 → 目标 | 格式 | 耗时 | 吞吐 | 文件/s |
|---|---|---:|---:|---:|
| qcow2 → local | common | 51.29 s | 97.0 MiB/s | 1,142.5 |
| qcow2 → NFS | common | 97.90 s | 50.8 MiB/s | 598.6 |
| qcow2 → local | aggregated | 16.86 s | 295.0 MiB/s | 3,476.7 |
| qcow2 → NFS | aggregated | 83.04 s | 59.9 MiB/s | 705.7 |

## 5. 关键结论

1. **本地普通格式最快**：热缓存下约 610 MiB/s 备份、152–296 MiB/s 恢复；聚合格式在热缓存下可达 740 MiB/s 备份。
2. **NFS 目标比 NFS 源更慢**：`local→NFS` 普通格式 60.1 MiB/s，而 `NFS→local` 为 162.6 MiB/s；NFS 目标端写入仍是主要瓶颈。
3. **SMB 普通格式对大量小文件极慢**：`local→SMB` common 仅 7.1 MiB/s、83.6 文件/s，5 GiB 需要约 11.7 分钟。
4. **聚合格式显著改善 SMB 目标**：同样 `local→SMB`，aggregated 提升到 116.8 MiB/s、42.6 s，约为 common 的 16 倍。
5. **SMB 源已通过 SMB2 compound 大幅改善**：`SMB→local` common 从超时（1500 s 仅 3.18 GiB）降到 234.72 s（21.2 MiB/s）；aggregated 从 468.40 s 降到 209.26 s（23.8 MiB/s）。
6. **聚合恢复写 SMB 的并发预算已修复**：优化前 aggregated 为 1222 s（4.1 MiB/s），第二轮优化后为 211.5 s（23.5 MiB/s），与 common 的 210.8 s 基本持平。
7. **qcow2 存储开销约为本地目录的 1.5–2 倍**：`local→qcow2` common 204.8 MiB/s，`qcow2→local` common 97.0 MiB/s；聚合恢复本地仍可达 295 MiB/s。

## 6. 本次已落地的性能修复

### 6.1 移除 SMB 逐文件硬链接探测

问题：SMB 目录枚举不提供硬链接计数，旧实现对每个文件执行 `open + FileStandardInformation + close`。5.86 万文件时扫描统计为：

```text
link_count=58600 total=556333.025 ms avg=9.494 ms
```

即仅硬链接探测就约 556 秒（9 分 16 秒）。

修复：利用 SMB 目录项已有 `file_id` 作为硬链接候选分组键，`HardlinkIndex` 仍按 `(devno, id)` 聚合；单成员组由控制文件规划器丢弃。修复后同一数据集扫描约 3 秒，`link_count=0`。

影响文件：`crates/fpt-transfer/src/smb/scanner.rs`

### 6.2 修正 SMB 自动并发上限

问题：实现中自动值为“每连接 8 个任务、上限 32”，与 CLI 文档的“每连接 2 个、上限 16”不一致。4 个 SMB 连接时会同时发起 32 个文件任务，实测出现长时间停顿。

修复：改为每连接 2 个、全局上限 16，4 连接默认 8 个并发任务。

影响文件：`crates/fpt-transfer/src/smb/backup/mod.rs`

### 6.3 限制远端客户端关闭阶段

问题：SMB 数据复制完成后，`source.finish()` / `target.finish()` 可能等待 SMB notification worker 而长期不返回，任务数据和 manifest 已完成但作业一直 running。

修复：源和目标 finalization 各加 15 秒上限，超时记录错误并继续完成作业。

影响文件：`crates/fpt-transfer/src/backup/aio/pipeline.rs`

### 6.4 恢复阶段保持恒定总并发预算

问题：聚合副本通常只有一个 restore control file，而普通副本会生成多个 control file。旧逻辑每个 subtask 都固定使用 `worker_count`：

- 聚合恢复：1 个 subtask x 8 workers = 8 个并发任务；
- 普通恢复：8 个 subtask x 8 workers = 64 个并发任务。

因此聚合恢复写 SMB 时只有普通恢复的 1/8 并发，吞吐从 24 MiB/s 掉到 4.1 MiB/s。

修复：按“本阶段实际 subtask 数”分配每个 subtask 的 worker/连接数，保持总预算为 `worker_count * max_concurrent_subtasks`（上限 64）。例如：

| 阶段 subtask 数 | 每个 subtask worker |
|---:|---:|
| 1 | 64 |
| 2 | 32 |
| 8 | 8 |

影响文件：`crates/fpt-transfer/src/job/restore_job.rs`

### 6.5 第二轮复测结果

| 场景 | 优化前 | 优化后 | 提升 |
|---|---:|---:|---:|
| `local→SMB` 恢复 aggregated | 1222.21 s / 4.1 MiB/s | 211.50 s / 23.5 MiB/s | 5.8x |
| `local→SMB` 恢复 common | 207.05 s / 24.0 MiB/s | 210.80 s / 23.6 MiB/s | 持平 |
| `qcow2→NFS` 恢复 aggregated | 103.98 s / 47.8 MiB/s | 83.04 s / 59.9 MiB/s | 1.25x |

### 6.6 NFS CREATE 内联文件元数据，消除逐文件 SETATTR

问题：NFS 目标端每个文件都执行 `CREATE` → `WRITE` → `SETATTR`。其中 `SETATTR` 只用于补写 mode/uid/gid/mtime，对 5.86 万个小文件意味着多出 5.86 万次 RPC。

修复：在 `CREATE UNCHECKED` 的 `sattr3` 中直接携带最终 mode/uid/gid/atime/mtime，成功创建后不再单独发 `SETATTR`。

影响文件：`crates/fpt-transfer/src/nfs/backup/writer.rs`

### 6.7 第三轮复测结果

| 场景 | 优化前 | 优化后 | 提升 |
|---|---:|---:|---:|
| `local→NFS` 备份 common | 82.77 s / 60.1 MiB/s | 60.49 s / 82.2 MiB/s | 1.37x |
| `NFS→NFS` 备份 common | 126.25 s / 39.4 MiB/s | 70.30 s / 70.7 MiB/s | 1.80x |
| `local→NFS` 备份 aggregated | 46.22 s / 107.6 MiB/s | 41.02 s / 121.2 MiB/s | 1.13x |
| `NFS→NFS` 备份 aggregated | 60.71 s / 81.9 MiB/s | 43.98 s / 113.1 MiB/s | 1.38x |

数据校验：`local→NFS` common 副本恢复到本地后，`fsdiff` 检查 58,890 个条目全部一致，文件 mode/uid/gid/mtime 保持一致。

### 6.8 SMB 源每个文件任务使用独立句柄缓存

问题：`SmbSource` 的 `file_cache` 是所有任务共享的 `Mutex<HashMap>`。复制管线为每个文件任务克隆 source，但所有克隆仍共享同一把全局锁；5 万个小文件会产生约 10 万次全局锁竞争。

修复：为每个任务克隆独立句柄缓存。多 block 文件仍在同一任务内复用句柄，短文件不再争抢全局 HashMap。

结果：`SMB→local` aggregated 备份 `468.40s → 446.20s`，`10.6 → 11.1 MiB/s`，提升约 4.7%。

影响文件：`crates/fpt-transfer/src/smb/backup/transport.rs`

## 7. 下一步优化建议（按收益排序）

1. **继续缩小 SMB 与 CIFS 的剩余差距**
   - 现状：compound 后 209 s / 23.8 MiB/s，CIFS 约 161.6 s / 30.8 MiB/s，剩余约 1.3x。
   - 方向：credit window、lease/oplock、OPEN_BY_FILE_ID、去掉 CREATE contexts、SMB→SMB server-side copy。
2. **优化 qcow2 → NFS 恢复**
   - 现状：普通格式 50.8 MiB/s，聚合格式已提升到 59.9 MiB/s。
   - 方向：恢复端 NFS 并发与 qcow2 读路径联合调优。
3. **建立多轮基准**
   - 当前为单轮结果，page cache 冷热差异明显（local common 8–12 s，aggregated 6.7–40.6 s）。
   - 建议固定 `drop_caches`、每格 3 次取中位数，并记录 CPU/磁盘/NFS/SMB 服务端指标。

## 8. SMB 原生小文件瓶颈分析

### 8.1 实验

- 数据集：4 KiB x 50,000、256 KiB x 5,000、1 MiB x 3,600，共 58,600 文件 / 4.86 GiB。
- 场景：SMB 源（原生 smb-rs 客户端）→ local 目标，aggregated 格式。
- 结果：446–468 s，约 128–131 文件/s，10.6–11.1 MiB/s。
- 对照：同一数据通过内核 CIFS 挂载读取 200 个 1 MiB 文件约 0.57 s（约 350 MiB/s）；local 源备份约 610 MiB/s。说明 SMB 服务端磁盘和网络不是瓶颈，瓶颈在逐文件 SMB 客户端路径。
- 扫描阶段仅约 3–8 s，且已移除逐文件硬链接探测，因此瓶颈在 copy 阶段。

### 8.2 协议层原因

SMB2 没有“一次读取多个文件”的批量数据操作。每个文件至少需要：

1. `CREATE`（打开文件，服务端做路径解析和句柄分配）
2. `READ`（读取数据）
3. `CLOSE`（释放句柄）

5.86 万文件约产生 17.6 万次请求/响应。4 KiB 文件只有一次 4 KiB READ，无法摊薄 CREATE/CLOSE 的固定成本，因此小文件吞吐由“文件数/s”而不是“字节/s”决定。

从 smb-rs trace 可以看到多个文件的 `CREATE` 在响应返回前已发出，说明连接上存在请求流水线，不是简单的“一问一答串行”。但每个文件仍必须完成自己的 CREATE/READ/CLOSE 生命周期。

### 8.3 实现层原因

结合 smb-rs 源码：

- `Resource::create` 固定附带两个 create context：
  - `MxAc`（QueryMaximalAccess）
  - `QFiD`（QueryOnDiskId）
  这两个 context 对 FPT 的只读顺序流没有直接价值，但每次打开文件都会增加服务端处理和响应内容。
- `ParallelWorker` 每条连接只有一个发送循环和一个接收循环，但支持多个 outstanding request；`SmbClientPool` 默认 4 条连接、自动 8 个 copy task。连接数从 4 提到 8、任务从 8 提到 16，实测无明显收益。
- 我们尝试把 `CLOSE` 放到后台异步执行：
  - 直接 drop 句柄（smb-rs 会为每次 drop spawn 一个 close task）导致 5 GiB 任务超过 600 s。
  - 用 8 个 permit 限制后台 close 仍然超过 600 s。
  - 原因：CLOSE 与 CREATE/READ 争用同一连接，后台 close 增加了 outstanding 请求压力，而不是减少关键路径。
- 将全局句柄缓存改为每任务独立缓存后，任务从 468 s 降到 446 s，说明实现层的锁竞争存在，但只占小头。

### 8.4 结论

当前 SMB 原生小文件瓶颈约 **90% 在协议/服务端逐文件 open/close 固定成本**，约 **10% 在 smb-rs 实现细节**（create contexts、全局缓存锁、close 调度）。单纯调连接数、任务数、buffer 大小不会带来数量级提升。

要获得数量级提升，需要结构性改动：

1. SMB2 compounding：把 `CREATE + READ + CLOSE` 合并为一个 compounded request，减少 round trip。
2. `OPEN_BY_FILE_ID`：扫描阶段保留 128-bit FileId，copy 阶段跳过路径解析。
3. SMB→SMB 使用 `srv_copy`（FSCTL_SRV_COPYCHUNK），避免数据进入客户端。
4. 受控的本地 CIFS 挂载快速路径：当 SMB share 已在本机挂载时，直接走挂载点。

### 8.5 SMB2 compound CREATE+READ+CLOSE 实现

已在 `smb-rs` 本地 fork 实现真正的 SMB2 related-operation compounding：

- 一次 transport send 内串联 `CREATE + READ + CLOSE`，设置 `NextCommand`、8 字节对齐、`SMB2_FLAGS_RELATED_OPERATIONS`。
- READ/CLOSE 使用 `FileId::FULL`，由服务端替换为 CREATE 返回的 FileId。
- 每个子请求独立签名，签名包含 `NextCommand` 和 padding。
- 接收端按 `NextCommand` 拆分 compound response，再按 message id 分发给各 waiter。
- 修复了 handler 链：Tree → Session → Channel → Connection 都必须转发 `sendo_compound`，否则会退化为逐条发送并返回 `STATUS_FILE_CLOSED`。

smb-rs 本地提交：`bdc59a8`。
Patched source 已 vendored 到 `vendor/smb-rs/`，FPT 通过 `[patch.crates-io]` 使用。

复测结果：

| 场景 | 优化前 | compound 后 | 提升 |
|---|---:|---:|---:|
| `SMB→local` common | >1500 s（3.18 GiB 超时） | 234.72 s / 21.2 MiB/s | 完成 |
| `SMB→local` aggregated | 468.40 s / 10.6 MiB/s | 209.26 s / 23.8 MiB/s | 2.24x |

与内核 CIFS 公平 `cp -a`（161.6 s / 30.8 MiB/s / 362 文件/s）相比，aggregated 已从 2.8x 差距缩小到约 1.3x；文件/s 从 131 提升到 280。

数据校验：compound 备份恢复正常；`fsdiff --compare-mtime` 检查 58,890 个条目完全一致。

## 9. 复现

```bash
cargo +1.89.0 build --release --features nfs,smb \
  --bin fptcli --bin fptserver --bin fpt-agent

# 目录存储：local + NFS
FPT_BENCH_LOCAL_ROOT=/opt/fpt_test_data \
python3 tests/perf/bench_matrix.py \
  --run-id baseline-ln --transports local,nfs \
  --formats common,aggregated --storage dir

# qcow2：local + NFS 源
FPT_BENCH_LOCAL_ROOT=/opt/fpt_test_data \
python3 tests/perf/bench_matrix.py \
  --run-id baseline-qcow2-ln --transports local,nfs \
  --formats common,aggregated --storage qcow2

# SMB 目标
FPT_BENCH_LOCAL_ROOT=/opt/fpt_test_data \
python3 tests/perf/bench_matrix.py \
  --run-id baseline-smb-target --sources local --targets smb \
  --restore-targets local --formats common,aggregated --storage dir
```

复测结果 JSON：`tests/perf/results/raw/baseline-smb-restore-r2.jsonl`、`tests/perf/results/raw/qcow2-r2.jsonl`、`tests/perf/results/raw/baseline-nfs-write-r2.jsonl`、`tests/perf/results/raw/smb-compound-r4.jsonl`。

单次结果 JSON 位于 `tests/perf/results/raw/`，完整报告由脚本生成到运行目录 `report.md`。
