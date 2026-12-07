---
title: ProtectManager
description: Hosts, protections, SLAs, jobs, and SQLite persistence
---

# ProtectManager

ProtectManager (PM) is the web management plane for Fpt. It can run alongside
the backup engine on a single PC, or as a server/container service while Agents
run on remote machines. PM stores hosts, protected sources, SLA schedules, users,
sessions, and job records in SQLite, and triggers backups through ProtectServer
and the existing task pipeline.

## Data Model

| Table | Purpose |
|---|---|
| `hosts` | Registered agents / protected machines |
| `protections` | Source path, target hint, format, retention, enabled flag |
| `slas` | Protection schedule, last run, next run |
| `jobs` | Backup job state linked to the server task UUID |
| `users` | Login accounts, Argon2 password hashes, and roles |
| `sessions` | Hashed opaque session tokens and expiry |

The standalone product UI is served by `fpt-manager`:

```bash
fpt-manager --pm-db /var/lib/fpt/pm.sqlite \
  --ui-dir /usr/local/share/fpt/manager \
  --protect-server-url https://10.0.0.10:3000
```

`fptserver --pm-db <PATH>` also embeds the PM REST API without the UI. On first
`fpt-manager` startup, if the database has no users, an administrator is created
with `--admin-password` or `FPT_PM_ADMIN_PASSWORD`; otherwise a random password
is printed once to stderr.

Browser clients use `/api/auth/login` and store the returned bearer token. PM
also accepts static `--token` / `--tokens-file` credentials for automation via
`Authorization: Bearer <token>` or `X-FPT-Token: <token>`.

## REST API

| Endpoint | Method | Description |
|---|---|---|
| `/pm/hosts` | GET / POST | List / register hosts |
| `/pm/protections` | GET / POST | List / create protections |
| `/pm/protections/:id` | PUT / DELETE | Update / delete a protection |
| `/pm/protections/:id/backup` | POST | Trigger a backup now |
| `/pm/backups` | POST | Create an ad-hoc backup task |
| `/pm/slas` | GET / POST | List / create SLAs |
| `/pm/slas/:id` | PUT / DELETE | Update / delete an SLA |
| `/pm/jobs` | GET | List job records |
| `/pm/jobs/:id` | GET | Get one job record |
| `/pm/jobs/:id/events` | GET | Structured Agent events for a job |
| `/pm/users` | GET / POST | List / create users (admin) |
| `/pm/users/:id` | GET / PUT / DELETE | Read / update / delete a user (admin) |

The UI uses the same endpoints under `/api/pm`. Authentication endpoints:

| Endpoint | Method | Description |
|---|---|---|
| `/api/auth/login` | POST | Exchange username/password for a session token |
| `/api/auth/me` | GET | Current user and role |
| `/api/auth/logout` | POST | Revoke the current session |

### Example

```bash
curl -X POST http://127.0.0.1:3920/api/pm/hosts \
  -H 'Content-Type: application/json' \
  -d '{"name":"agent-1","address":"10.0.0.12","agent_url":"https://10.0.0.12:3900"}'

curl -X POST http://127.0.0.1:3920/api/pm/protections \
  -H 'Content-Type: application/json' \
  -d '{
    "host_id":"<host-id>",
    "name":"data",
    "source":"/opt/data",
    "target":"/unused",
    "format":"common",
    "retention_secs":604800
  }'

curl -X POST http://127.0.0.1:3920/api/pm/protections/<protection-id>/backup

curl -X POST http://127.0.0.1:3920/api/pm/slas \
  -H 'Content-Type: application/json' \
  -d '{
    "protection_id":"<protection-id>",
    "interval_secs":86400,
    "start_immediately":false
  }'
```

## SLA Scheduling

`--sla-tick-secs` controls the scheduler tick (default 5 seconds). On each tick:

1. Query enabled SLAs whose `next_run_unix <= now`.
2. Advance the SLA (`last_run`, `next_run = now + interval`).
3. Build a backup task from the protection.
4. Submit it through the same `spawn_task` path as manual jobs.

`start_immediately=true` makes the first run due on the next tick. Otherwise the
first run is one interval after creation.

`target` is a hint for non-FSM deployments. With `--fsm-root`, ProtectServer
allocates the copy and overrides the target from the FSM lease.

## Job Events

Agents push structured progress events to ProtectManager during task execution.
PM stores the raw label and JSON parameters; the web UI applies the localized
label mapping. This avoids parsing free-form logs and gives users a readable
timeline such as scan progress, copied file counts, and copy creation.

## Job Lifecycle

- `/pm/protections/:id/backup` and SLA triggers record a job keyed by task UUID.
- `/pm/backups` creates a manual backup for a selected host without a saved
  protection and records it with an empty protection id.
- ProtectServer routes each task to the `agent_url` carried by the task spec.
  Protection and SLA tasks resolve the URL from their host; manual tasks resolve
  it from `host_id`. ProtectServer's global `--agent-url` remains the fallback.
- Job state is updated when the agent process exits (`completed`/`failed`).
- Backup and restore tasks are persisted (`kind=backup|restore`).
- Existing `/tasks/:uuid` endpoints remain the source of live task status.

## Limitations

- PM uses SQLite (the `sqlite` feature); it is disabled in builds without it.
- Roles are `viewer`, `operator`, and `admin`; user management is admin-only.
- Agent registrations validate names, addresses, and URLs, then perform an
  `agent.health` handshake. Unreachable agents remain registered with status
  `unreachable` and can be rechecked.
- Protection paths/formats and schedule intervals are validated server-side.
- Restore job records are not yet persisted in PM.
- The UI is a standard React SPA. Future Tauri/Electron shells can reuse it by
  replacing the platform token store and setting `VITE_API_BASE`.
