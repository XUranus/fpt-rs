# Windows ProtectAgent

ProtectServer, ProtectManager, and FSM are Linux services. The ProtectAgent can
run on Windows and connect to a Linux ProtectServer over HTTPS/mTLS.

## Files

Place:

```text
C:\fpt\fpt-agent.exe
C:\ProgramData\fpt\agent.json
C:\ProgramData\fpt\tls\*
```

Example `agent.json`:

```json
{
  "host": "0.0.0.0",
  "port": 3900,
  "runtime_dir": "C:\\ProgramData\\fpt-agent",
  "max_scanners": 2,
  "max_subtasks": 4,
  "tls_cert": "C:\\ProgramData\\fpt\\tls\\agent.crt",
  "tls_key": "C:\\ProgramData\\fpt\\tls\\agent.key",
  "tls_client_ca": "C:\\ProgramData\\fpt\\tls\\ca.crt",
  "worker_exe": "C:\\fpt\\fpt-agent.exe"
}
```

Use the same certificate scripts from `deploy/certs` on Linux or generate
equivalent certs with a Windows PKI. The agent requires a client certificate
signed by the ProtectServer CA when connecting to ProtectServer; ProtectServer
must trust the agent certificate (`--agent-ca`).

## Run as a service

A Windows service wrapper is recommended. With NSSM:

```powershell
nssm install fpt-agent "C:\fpt\fpt-agent.exe" serve --config "C:\ProgramData\fpt\agent.json"
nssm set fpt-agent AppDirectory "C:\fpt"
nssm set fpt-agent AppStdout "C:\ProgramData\fpt-agent\service.log"
nssm set fpt-agent AppStderr "C:\ProgramData\fpt-agent\service.log"
nssm set fpt-agent Start SERVICE_AUTO_START
nssm start fpt-agent
```

Alternatively use Task Scheduler with "Run whether user is logged on or not".

## Cancellation

Windows has no POSIX SIGTERM. Running-task cancellation uses the scheduler's
`CANCEL` marker file:

```text
<runtime_dir>\<task-uuid>\CANCEL
```

The worker polls this marker, sets its cooperative `CancelToken`, and exits with
`stopped`. If the worker does not stop within 5 seconds, the scheduler calls
`Child::kill()`.

On Unix the same scheduler additionally sends `SIGTERM`, but the marker path is
identical.

## Logs

Each task has an isolated directory:

```text
<runtime_dir>\<uuid>\
  request.json
  status.json
  agent.log
```

Worker stdout/stderr go to `agent.log`. ProtectServer's
`/tasks/:uuid/logs` proxies this log through JSON-RPC.

## Restart Recovery

On agent restart the scheduler scans `runtime_dir`:

- queued (`created`) tasks are re-queued;
- starting/running/stopping tasks are marked `failed` with an interrupted
  message;
- completed/failed/stopped history is retained.

This applies to Windows exactly as on Linux.

## Firewall and paths

- Allow inbound agent port only from ProtectServer.
- ProtectServer must be able to reach the agent URL (`https://agent:3900`).
- Source/target paths in tasks must be valid Windows paths or NFS/SMB URLs.
- The agent may need elevated privileges for ACL scanning, symlink/reparse
  handling, and NFS/CIFS kernel mounts.

## Known limitations

- FSM (LVM/qcow2/NFS/SMB export management) is Linux-only.
- Windows service control is delegated to NSSM/Task Scheduler; the agent binary
  does not implement the native Windows Service Control Manager protocol.
- SIGHUP TLS reload is Unix-only; restart the Windows agent to pick up rotated
  certificates.
