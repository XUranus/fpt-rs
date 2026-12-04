---
sidebar_position: 2
title: fptserver 参考
description: fptserver RPC 和 REST API 服务器的完整参考
---

# fptserver 参考

`fptserver` 是 ProtectServer 的启动程序。它将备份、恢复和扫描操作暴露为 JSON-RPC 和 REST API 端点，并把执行分派给 `fpt-agent` 工作进程。服务器负责任务状态与生命周期，Agent 负责扫描/备份/恢复执行。

**源文件：** `src/bin/fptserver.rs`、`src/bin/fpt-agent.rs`、`src/agent/`

## CLI 标志

| 标志 | 默认值 | 描述 |
|---|---|---|
| `--host <HOST>` | `127.0.0.1` | 绑定地址 |
| `--port <PORT>` | `3000` | 监听端口 |
| `--runtime-dir <DIR>` | `/tmp/fptserver` | 任务文件、日志、状态的目录 |
| `--max-scanners-count <N>` | `1` | 最大并发扫描器任务 |
| `--max-subtasks-count <N>` | `4` | 最大并发子任务进程 |
| `--agent-url <URL>` | 关闭 | 提交任务到常驻 `fpt-agent serve` |
| `--agent-ca <FILE>` | 系统根证书 | 校验 Agent TLS 证书的 CA |
| `--agent-cert <FILE>` | — | Agent mTLS 客户端证书 |
| `--agent-key <FILE>` | — | Agent mTLS 客户端私钥 |
| `--agent-bin <PATH>` | 同级 `fpt-agent` | 本地 worker 可执行文件，也可用 `FPT_AGENT_BIN` |
| `--fsm-url <URL>` | 关闭 | 使用独立 `fpt-fsm` 服务 |
| `--fsm-token <TOKEN>` | 关闭 | 独立 FSM Bearer Token |
| `--fsm-ca <FILE>` | 系统根证书 | FSM TLS CA |
| `--fsm-cert <FILE>` | — | FSM mTLS 客户端证书 |
| `--fsm-key <FILE>` | — | FSM mTLS 客户端私钥 |
| `--rpc-token <TOKEN>` | 关闭 | `/rpc` 旧版 admin Bearer Token |
| `--rpc-tokens-file <FILE>` | 关闭 | `/rpc` 角色 Token 文件 |
| `--audit-log <FILE>` | 关闭 | `/rpc` JSON-lines 审计日志 |
| `--tls-cert <FILE>` | — | ProtectServer TLS 证书 |
| `--tls-key <FILE>` | — | ProtectServer TLS 私钥 |
| `--tls-client-ca <FILE>` | — | ProtectServer 客户端证书 CA |
| `--fsm-root <DIR>` | 关闭 | 启用本地 FSM 仓库根目录 |
| `--fsm-state-dir <DIR>` | `<root>/.fsm` | FSM 租约持久化目录 |
| `--fsm-quota-gb <N>` | `0` | 每仓库准入配额（0 不限） |
| `--fsm-auto-grow-threshold-percent <N>` | `0` | 自动扩容阈值（0 关闭） |
| `--fsm-auto-grow-step-gb <N>` | `1` | 自动扩容步长 |
| `--fsm-auto-grow-max-gb <N>` | `0` | 自动扩容上限（0 使用配额） |
| `--fsm-project-quota-mount <DIR>` | — | XFS project 硬配额挂载点 |
| `--gc-interval-secs <N>` | `3600` | 定期过期扫描（`0` 关闭） |
| `--fsm-backend <KIND>` | `dir` | `dir`、`nfs` 或 `smb` |
| `--fsm-nfs-host <HOST>` | — | NFS 对外主机名（nfs 后端必填） |
| `--fsm-nfs-clients <SPEC>` | `*` | NFS 客户端限制 |
| `--fsm-exports-file <FILE>` | `/etc/exports.d/fpt-managed.exports` | 管理的 exports 文件 |
| `--fsm-nfs-no-manage-exports` | 关闭 | 不写 exports、不执行 exportfs |
| `--fsm-smb-host <HOST>` | — | SMB 对外主机名（smb 后端必填） |
| `--fsm-smb-share <NAME>` | `fpt` | 管理的 Samba 共享名 |
| `--fsm-smb-user <USER>` | — | Agent 使用的 SMB 用户名 |
| `--fsm-smb-password-ref <REF>` | `env:FPT_SMB_PASSWORD` | `env:NAME`、`file:PATH` 或字面值 |
| `--fsm-smb-no-manage-share` | 关闭 | 不执行 net conf/smbcontrol |
| `--fsm-image-size-gb <N>` | `10` | 新 qcow2 卷虚拟大小 |
| `--fsm-image-fs <FS>` | `xfs` | `xfs` 或 `ext4` |
| `--fsm-image-format <FMT>` | `qcow2` | qemu-img/qemu-nbd 容器格式 |
| `--fsm-image-mount-options <OPT>` | `noatime` | 挂载选项 |
| `--fsm-image-no-manage` | 关闭 | 跳过 qemu-nbd/mount，使用已有挂载目录 |
| `--fsm-image-access <KIND>` | `local` | 镜像卷访问方式：local/nfs/smb |
| `--fsm-smb-force-user <USER>` | — | Samba `force user` |
| `--pm-db <PATH>` | 关闭 | 启用 ProtectManager SQLite 数据库 |
| `--sla-tick-secs <N>` | `5` | SLA 调度器 tick 间隔 |
| `--pm-token <TOKEN>` | 关闭 | `/pm` 接口 Bearer Token 认证 |

## REST API

| 端点 | 方法 | 描述 |
|---|---|---|
| `/health` | GET | 健康检查 |
| `/tasks` | GET | 列出所有任务 |
| `/tasks/:uuid` | GET | 获取任务状态 |
| `/tasks/:uuid/status` | GET | 获取任务状态 |
| `/tasks/:uuid/logs` | GET | 获取任务日志 |
| `/fsm/leases` | GET | 列出 FSM 租约 |
| `/fsm/leases/:lease_id` | GET | 获取单个 FSM 租约 |
| `/fsm/leases/:lease_id/release` | POST | 释放运行时资源，保留数据 |
| `/fsm/leases/:lease_id` | DELETE | 删除副本（仅 released/failed/orphaned） |
| `/fsm/leases/:lease_id/retention` | POST | 设置保留期限 |
| `/fsm/gc` | POST | 立即执行过期扫描 |
| `/rpc` | POST | JSON-RPC 2.0 端点 |

## JSON-RPC 方法

| 方法 | 描述 |
|---|---|
| `task.create_scan` | 创建新的扫描任务 |
| `task.create_backup` | 创建新的备份任务 |
| `task.create_restore` | 创建新的恢复任务 |
| `task.stop` | 优雅停止任务（SIGTERM） |
| `task.kill` | 强制终止任务（SIGKILL） |
| `task.get` | 获取任务状态 |
| `task.list` | 列出所有任务 |

## 任务生命周期

```mermaid
stateDiagram-v2
    [*] --> Created: task.create_*
    Created --> Starting: 工作进程已生成
    Starting --> Running: 工作进程写入 Running
    Running --> Completed: 任务成功完成
    Running --> Failed: 任务错误或工作进程崩溃
    Running --> Stopping: task.stop (SIGTERM)
    Stopping --> Stopped: 工作进程退出
    Running --> Killed: task.kill (SIGKILL)
```

## 示例

### 启动服务器

```bash
fptserver --host 0.0.0.0 --port 8080 --runtime-dir /var/fptserver \
    --max-scanners-count 2 --max-subtasks-count 8
```

### 创建备份任务

```bash
curl -X POST http://localhost:8080/rpc \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "task.create_backup",
    "params": {
      "source": "/opt/data",
      "target": "/backup/data",
      "format": "common",
      "jobs": 4,
      "verbose": 1
    }
  }'
```
