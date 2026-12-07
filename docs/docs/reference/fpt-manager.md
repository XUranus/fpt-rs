---
title: fpt-manager
description: ProtectManager service and web UI
---

# fpt-manager

`fpt-manager` is the ProtectManager management plane. It stores hosts,
protections, SLAs, jobs, users, and sessions; serves the React web console; and
submits backups to ProtectServer over JSON-RPC.

## Usage

```bash
fpt-manager \
  --pm-db /var/lib/fpt/pm.sqlite \
  --ui-dir /usr/local/share/fpt/manager \
  --protect-server-url https://127.0.0.1:3000 \
  --protect-server-ca /etc/fpt/tls/ca.crt \
  --protect-server-cert /etc/fpt/tls/manager-client.crt \
  --protect-server-key /etc/fpt/tls/manager-client.key
```

Open `http://127.0.0.1:3920/`.

## Bootstrap

When the database has no users, the first startup creates an administrator:

```bash
FPT_PM_ADMIN_PASSWORD='change-me' fpt-manager ...
```

or:

```bash
fpt-manager --admin-user admin --admin-password 'change-me' ...
```

If no password is supplied, a random password is printed once to stderr. It is
never displayed again.

## UI build

```bash
cd web/manager
npm ci
npm run build
```

`fpt-manager` serves `--ui-dir` and falls back to `index.html` for client-side
routes. Static assets are served from `/assets`.

## Authentication

Users sign in at `/api/auth/login`. The server stores only a SHA-256 hash of the
opaque session token; passwords are hashed with Argon2. Sessions expire after
`--session-ttl-secs` (default 12 hours).

Roles:

| Role | Capabilities |
|---|---|
| `viewer` | Read hosts, protections, schedules, jobs |
| `operator` | Viewer + create/edit + trigger backups |
| `admin` | All operations + user management |

Static service tokens from `--token` or `--tokens-file` continue to work for
automation.

## Options

| Option | Default | Description |
|---|---|---|
| `--host` | `127.0.0.1` | Listen address |
| `--port` | `3920` | Listen port |
| `--pm-db` | required | SQLite database path |
| `--ui-dir` | `web/manager/dist` | Built React UI directory |
| `--public-url` | `http://127.0.0.1:<port>` | Base URL Agents use for job-event callbacks |
| `--event-token` | random per startup | Shared token for Agent event callbacks |
| `--admin-user` | `admin` | Bootstrap administrator username |
| `--admin-password` | env | Bootstrap password; random if omitted |
| `--session-ttl-secs` | `43200` | Session lifetime |
| `--token` | | Legacy static admin token |
| `--tokens-file` | | Static role token file |
| `--audit-log` | | JSON-lines audit output |
| `--protect-server-url` | `http://127.0.0.1:3000` | ProtectServer RPC endpoint |
| `--protect-server-token` | | ProtectServer RPC token |
| `--protect-server-ca` | | ProtectServer CA |
| `--protect-server-cert` | | ProtectServer client certificate |
| `--protect-server-key` | | ProtectServer client key |
| `--agent-ca` | | CA used to verify Agent TLS |
| `--agent-cert` | | Agent client certificate |
| `--agent-key` | | Agent client key |
| `--agent-check-timeout-secs` | `3` | Agent handshake timeout |
| `--sla-tick-secs` | `5` | SLA scheduler interval; `0` disables |
| `--cors-origin` | | Extra allowed browser origin; repeatable |

## UI/API routes

| Endpoint | Description |
|---|---|
| `/` | React management console |
| `/api/auth/login` | Login |
| `/api/auth/me` | Current user |
| `/api/auth/logout` | Revoke session |
| `/api/pm/system` | Deployment mode and control-plane summary |
| `/api/pm/agent/probe` | Validate URL and test Agent handshake |
| `/api/pm/hosts/:id/check` | Re-test a registered Agent |
| `/api/pm/backups` | Create an ad-hoc backup task |
| `/api/pm/jobs/:id/events` | Structured, user-facing job events |
| `/api/pm/jobs/export` | ZIP export of selected job logs and events |
| `/api/pm/protections/:id/copies` | List retained backup copies and chains |
| `/api/pm/protections/:id/copies/:name/restore` | Restore a selected copy (full or fine-grained) |
| `/api/pm/protections/:id/copies/:name/index` | Get index status or generate the file-set index |
| `/api/pm/protections/:id/copies/:name/tree` | Browse the indexed file tree |
| `/api/pm/protections/:id/copies/:name` | Delete a selected copy |
| `/api/pm/*` | Management REST API used by the UI |
| `/pm/*` | Legacy-compatible management REST API for automation |
| `/health` | Liveness probe |

## Ad-hoc backups

`POST /api/pm/backups` creates a backup task without a saved protection:

```json
{
  "host_id": "<agent-id>",
  "source": "/home/me/Documents",
  "target": "",
  "format": "common",
  "retention_secs": 604800,
  "verify": true,
  "hardlink": false,
  "delete": false,
  "mtime": false,
  "sync": false,
  "create_index": true
}
```

The selected `host_id` is resolved to that Agent's `agent_url`. ProtectServer
routes the task to that Agent instead of its global `--agent-url`. The task is
recorded in PM jobs with an empty `protection_id`; the UI labels it as
`Manual backup`. The Jobs page exposes this through **New backup**.

Protection-triggered backups and SLAs also route to the Agent recorded on the
Protection's host. This allows one ProtectServer to dispatch tasks to multiple
Agents.

## Copy management and restore

Protections expose their retained copies through ProtectServer/FSM. The UI
groups copies into chains (full copy followed by incremental copies) and can
restore any selected copy.

Restore request body:

```json
{
  "target_mode": "original",
  "target": "",
  "policy": "replace",
  "paths": ["/dir1", "/dir1/file.txt"]
}
```

- `target_mode`: `original` (use the protection source) or `new`
- `target`: required absolute path or `nfs://` / `smb://` URL for `new`
- `policy`: `replace`, `skip`, or `newer` (only overwrite older files)
- `paths`: optional source-relative paths for fine-grained restore. Directory
  paths restore the entire subtree. Fine-grained restore requires a ready
  file-set index and common-format copies.

## File index and fine-grained restore

Fine-grained restore is backed by a per-copy file-set index stored under
`M_REPO/index`. The index is a read-mostly SQLite database and works on Linux,
macOS, and Windows. It is derived from the copy's scanner metadata; the
production source is not rescanned. Directory listings use keyset pagination
and do not read the whole directory.

- Protections have an `auto_index` flag. When enabled, a successful backup
  automatically queues an independent `fileset_index` job.
- Ad-hoc backups can set `create_index: true`.
- Existing copies can be indexed from the copy drawer (**Generate file index**).
- Only copies with `index_state = ready` expose the fine-grained restore tree.
- Aggregated fine-grained restore is not implemented in the first phase.

Index browsing is lazy and paginated:

```text
GET /api/pm/protections/:id/copies/:name/tree?path=/dir1&limit=500
```

The response returns immediate children; directories can be expanded
recursively without loading the whole tree.

## Host inventory

Agent health reports the hostname, OS, OS version, architecture, CPU model,
CPU count, and memory. ProtectManager stores these fields on the host record, so
the Agents page can show the OS icon, hardware summary, IP address, and Agent
management port without exposing the raw Agent URL.

## Job logs

The Jobs page keeps logs out of the detail view. Select one or more jobs and use
**Export logs** to download a ZIP containing `job.json`, `events.json`, and the
raw `agent.log` for each task.

## Job events

Agents report structured events such as `job_started`, `scan_progress`,
`scan_completed`, `backup_progress`, `copy_created`, and `job_completed`.
Each event carries a stable label plus parameters such as file count, directory
count, bytes, source, target, and copy UUID. ProtectManager persists them in
`job_events` and serves them from `GET /api/pm/jobs/:id/events`.

The UI maps labels to localized messages. Raw task logs are loaded from the
Agent first and fall back to ProtectServer, so Job Details remains usable after
ProtectServer restarts or forgets an old task.

Events are posted to the manager's internal callback URL. Set `--public-url`
when the manager is not reachable at `127.0.0.1:<port>` from Agents.

## Validation and handshake

- Host and protection names are length/character checked.
- Agent URLs must be `http://` or `https://` origins without credentials,
  query strings, fragments, or paths.
- Manual backup tasks require `host_id`; the host's Agent URL is placed on the
  task for ProtectServer routing.
- Addresses must be IPv4, IPv6, or DNS hostnames.
- Protection sources/targets must be absolute paths or `nfs://` / `smb://`
  URLs. Formats are limited to `common` and `aggregated`.
- Schedule intervals are limited to 60 seconds through 10 years.
- Creating or updating an Agent calls `agent.health` over JSON-RPC and records
  `online` or `unreachable`; failures do not discard the registration.

See [ProtectManager](../concepts/protect-manager.md) for the data model.
