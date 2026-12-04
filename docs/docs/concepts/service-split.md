---
title: Service Split
description: Running ProtectServer, ProtectManager, FSM, and ProtectAgent as separate services
---

# Service Split

Production deployments can run four independent processes:

```text
fpt-fsm        storage / filesystem / volume lifecycle
fptserver      ProtectServer: task API + agent orchestration
fpt-manager    ProtectManager: hosts, protections, SLAs, jobs
fpt-agent      ProtectAgent: backup/restore execution + scheduler
```

The embedded modes remain available for development/tests (`fptserver --fsm-root`,
`fptserver --pm-db`), but production should use the standalone services.

## Topology

```mermaid
graph LR
    PM[fpt-manager :3920] -->|JSON-RPC task.create_*| PS[fptserver :3000]
    PS -->|FSM HTTP| FSM[fpt-fsm :3910]
    PS -->|task.submit/get| AG[fpt-agent :3900]
    AG -->|NFS/SMB/local| ST[(storage)]
    PS -->|NFS/SMB/local| ST
```

## FSM Service

```bash
fpt-fsm --host 0.0.0.0 --port 3910 \
  --token "$FPT_FSM_TOKEN" \
  --root /srv/fpt \
  --state-dir /srv/fpt/.fsm \
  --backend qcow2 --image-access smb \
  --image-size-gb 10 --image-fs xfs \
  --smb-host 10.0.0.10 --smb-share fpt \
  --smb-user backup --smb-password-ref env:FPT_SMB_PASSWORD \
  --gc-interval-secs 3600
```

Endpoints are served under `/fsm`:

```text
POST   /fsm/leases
POST   /fsm/restore
POST   /fsm/leases/:id/{activate,finalize,release,abort}
GET    /fsm/leases
GET    /fsm/leases/:id
POST   /fsm/leases/:id/retention
POST   /fsm/gc
POST   /fsm/repos/:id/detach
POST   /fsm/repos/:id/grow
DELETE /fsm/repos/:id
```

Backends: `dir`, `nfs`, `smb`, `qcow2`. qcow2 can expose volumes as
`local`, `nfs`, or `smb`.

## ProtectServer

```bash
fptserver --host 0.0.0.0 --port 3000 \
  --runtime-dir /var/lib/fpt/server \
  --fsm-url http://127.0.0.1:3910 \
  --fsm-token "$FPT_FSM_TOKEN" \
  --rpc-token "$FPT_RPC_TOKEN" \
  --agent-url http://127.0.0.1:3900
```

- `--fsm-url` uses the standalone FSM service (no local mounts in ProtectServer).
- `--agent-url` uses the long-lived ProtectAgent scheduler.
- Without `--fsm-url`, `--fsm-root` enables the embedded FSM compatibility mode.

## ProtectManager

```bash
fpt-manager --host 0.0.0.0 --port 3920 \
  --pm-db /var/lib/fpt/pm.sqlite \
  --token "$FPT_PM_TOKEN" \
  --protect-server-url http://127.0.0.1:3000 \
  --protect-server-token "$FPT_RPC_TOKEN" \
  --sla-tick-secs 5
```

PM stores hosts/protections/SLAs/jobs locally and submits backups to
ProtectServer via JSON-RPC. It polls `task.get` and updates its own Job records
when tasks finish.

## Security Boundary

- FSM should be reachable only by ProtectServer (private network) and should
  require `fpt-fsm --token`.
- ProtectServer `/rpc` should require `--rpc-token`; Manager sends it via
  `--protect-server-token`.
- ProtectServer uses `--fsm-token` when calling the standalone FSM.
- Manager REST endpoints should use `--token` and/or a trusted reverse proxy.
- Agent control plane should use mTLS (`fpt-agent serve --tls-*` and
  `fptserver --agent-ca/--agent-cert/--agent-key`).
- NFS/SMB exports should be scoped to agent/ProtectServer addresses.
