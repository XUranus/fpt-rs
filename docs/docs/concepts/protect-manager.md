---
title: ProtectManager
description: Hosts, protections, SLAs, jobs, and SQLite persistence
---

# ProtectManager

ProtectManager (PM) is the control plane embedded in `fptserver`. It stores
hosts, protected sources, SLA schedules, and job records in SQLite, and triggers
backups through the existing task pipeline and FSM.

## Data Model

| Table | Purpose |
|---|---|
| `hosts` | Registered agents / protected machines |
| `protections` | Source path, target hint, format, retention, enabled flag |
| `slas` | Protection schedule, last run, next run |
| `jobs` | Backup job state linked to the server task UUID |

PM is enabled with `fptserver --pm-db <PATH>`. Without `--pm-db`, the existing
JSON-RPC task API still works but PM endpoints are disabled.

`--pm-token <TOKEN>` requires `Authorization: Bearer <token>` or
`X-FPT-Token: <token>` on every `/pm` request.

## REST API

| Endpoint | Method | Description |
|---|---|---|
| `/pm/hosts` | GET / POST | List / register hosts |
| `/pm/protections` | GET / POST | List / create protections |
| `/pm/protections/:id` | PUT / DELETE | Update / delete a protection |
| `/pm/protections/:id/backup` | POST | Trigger a backup now |
| `/pm/slas` | GET / POST | List / create SLAs |
| `/pm/slas/:id` | PUT / DELETE | Update / delete an SLA |
| `/pm/jobs` | GET | List job records |
| `/pm/jobs/:id` | GET | Get one job record |

### Example

```bash
curl -X POST http://127.0.0.1:8080/pm/hosts \
  -H 'Content-Type: application/json' \
  -d '{"name":"agent-1","address":"10.0.0.12"}'

curl -X POST http://127.0.0.1:8080/pm/protections \
  -H 'Content-Type: application/json' \
  -d '{
    "host_id":"<host-id>",
    "name":"data",
    "source":"/opt/data",
    "target":"/unused",
    "format":"common",
    "retention_secs":604800
  }'

curl -X POST http://127.0.0.1:8080/pm/protections/<protection-id>/backup

curl -X POST http://127.0.0.1:8080/pm/slas \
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

## Job Lifecycle

- `/pm/protections/:id/backup` and SLA triggers record a job keyed by task UUID.
- Job state is updated when the agent process exits (`completed`/`failed`).
- Backup and restore tasks are persisted (`kind=backup|restore`).
- Existing `/tasks/:uuid` endpoints remain the source of live task status.

## Limitations

- PM uses SQLite (the `sqlite` feature); it is disabled in builds without it.
- There is no user authentication/tenant isolation yet; bind PM to a trusted
  network or put it behind an authenticating reverse proxy.
- Restore job records are not yet persisted in PM.
