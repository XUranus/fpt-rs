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

Agent backends are selected through the [Plugin framework](plugins.md).

The embedded modes remain available for development/tests (`fptserver --fsm-root`,
`fptserver --pm-db`), but production should use the standalone services.

## Configuration Files

All service binaries accept `--config <FILE>` before/after their existing CLI
flags (or `--config=<FILE>`). The file is a flat JSON object whose keys are long
CLI flags; underscores and dashes are equivalent.

```json
{
  "host": "0.0.0.0",
  "port": 3910,
  "root": "/srv/fpt",
  "state_dir": "/srv/fpt/.fsm",
  "token": "fsm-token",
  "tls_cert": "/etc/fpt/fsm.crt",
  "tls_key": "/etc/fpt/fsm.key",
  "tls_client_ca": "/etc/fpt/ca.crt",
  "audit_log": "/var/log/fpt/fsm-audit.jsonl",
  "gc_interval_secs": 3600,
  "quota_gb": 500,
  "auto_grow_threshold_percent": 85,
  "auto_grow_step_gb": 50,
  "auto_grow_max_gb": 1000,
  "project_quota_mount": "/srv/fpt"
}
```

```bash
fpt-fsm --config /etc/fpt/fsm.json
```

Rules:

- boolean `true` emits a flag; `false`/`null` skips it;
- arrays emit repeated flags;
- explicit CLI arguments after `--config` override file values;
- `fpt-agent` supports `fpt-agent serve --config agent.json` and
  `fpt-agent worker --config agent.json`;
- nested JSON objects are not supported; use flat flag keys.

This works for `fptserver`, `fpt-manager`, `fpt-fsm`, and `fpt-agent`.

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
  --tls-cert fsm.crt --tls-key fsm.key --tls-client-ca ca.crt \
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
  --fsm-url https://127.0.0.1:3910 \
  --fsm-token "$FPT_FSM_TOKEN" \
  --fsm-ca ca.crt --fsm-cert protect-server.crt --fsm-key protect-server.key \
  --tls-cert protect-server.crt --tls-key protect-server.key --tls-client-ca ca.crt \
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
  --protect-server-url https://127.0.0.1:3000 \
  --protect-server-token "$FPT_RPC_TOKEN" \
  --protect-server-ca ca.crt \
  --protect-server-cert manager.crt --protect-server-key manager.key \
  --sla-tick-secs 5
```

PM stores hosts/protections/SLAs/jobs/users/sessions locally and submits
backups to ProtectServer via JSON-RPC. Every task carries the selected Agent's
`agent_url`, so one ProtectServer can route tasks to many Agents. It polls `task.get` and updates its own
Job records when tasks finish. `fpt-manager` also serves the React management UI
at `/`; build it with `npm ci && npm run build` in `web/manager` and pass
`--ui-dir /usr/local/share/fpt/manager`.

Users sign in with a username and password. Sessions are opaque bearer tokens
stored as SHA-256 hashes with a configurable expiry. Static role tokens remain
supported for automation.

## Security Boundary

- FSM should be reachable only by ProtectServer and should require
  `fpt-fsm --token` and/or mTLS (`--tls-client-ca`).
- ProtectServer `/rpc` should require `--rpc-token`; Manager sends it via
  `--protect-server-token`. Enable mTLS with ProtectServer `--tls-client-ca`
  and Manager `--protect-server-ca/--protect-server-cert/--protect-server-key`.
- ProtectServer uses `--fsm-token` and
  `--fsm-ca/--fsm-cert/--fsm-key` when calling the standalone FSM.
- Manager REST endpoints should use user sessions, `--token`, and/or a trusted
  reverse proxy.
- Tokens can be combined with mTLS: TLS authenticates the service, the token
  adds an application-level authorization check.

### Role Tokens

`fpt-fsm` and `fpt-manager` accept `--tokens-file <FILE>`:

```json
{
  "tokens": [
    { "token": "viewer-token", "role": "viewer" },
    { "token": "operator-token", "role": "operator" },
    { "token": "admin-token", "role": "admin" }
  ]
}
```

`fpt-fsm` and `fpt-manager` also accept `--audit-log <FILE>` for JSON-lines
audit records:

```json
{"ts":"...","service":"protect-manager","method":"POST","path":"/pm/protections","status":200,"role":"operator","elapsed_ms":2}
```

Rejected authentication/authorization requests are logged with
`role="anonymous"` and their `401`/`403` status.

Method mapping:

| HTTP method | Required role |
|---|---|
| GET / HEAD / OPTIONS | viewer |
| POST / PUT / PATCH | operator |
| DELETE | admin |

`--token` is a legacy admin token. ProtectServer `/rpc` accepts
`--rpc-tokens-file` with the same format.`)
- `fpt-fsm`, `fptserver`, and `fpt-agent serve` reload their certificate/key and
  client CA on `SIGHUP`:

```bash
kill -HUP <pid>
```

Clients keep working after reload; new TLS connections use the new
certificate.
- Agent control plane should use mTLS (`fpt-agent serve --tls-*` and
  `fptserver --agent-ca/--agent-cert/--agent-key`).
- NFS/SMB exports should be scoped to agent/ProtectServer addresses.
