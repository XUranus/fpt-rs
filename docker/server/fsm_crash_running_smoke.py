#!/usr/bin/env python3
"""Crash injection: server dies while a task is running; on restart, stale
qcow2 runtime resources are detached and the lease becomes orphaned."""

from __future__ import annotations

import json
import os
import signal
import socket
import subprocess
import time
import urllib.request
from pathlib import Path

SERVER = "/opt/fpt/fptserver"
AGENT = "/opt/fpt/fpt-agent"
SOURCE = Path("/tmp/fpt-running-crash/source")
FSM_ROOT = Path("/srv/fpt-running-crash")
RUNTIME = Path("/tmp/fpt-running-crash/runtime")
AGENT_RUNTIME = Path("/tmp/fpt-running-crash/agent-runtime")
MOUNT = FSM_ROOT / "mnt" / "prot-1"


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def rpc(port: int, method: str, params: dict) -> dict:
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/rpc",
        data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.load(resp)


def start_server(port: int, env: dict, agent_port: int) -> subprocess.Popen:
    proc = subprocess.Popen(
        [
            SERVER,
            "--host", "127.0.0.1",
            "--port", str(port),
            "--runtime-dir", str(RUNTIME),
            "--fsm-root", str(FSM_ROOT),
            "--fsm-backend", "qcow2",
            "--fsm-image-access", "smb",
            "--fsm-image-size-gb", "2",
            "--fsm-image-fs", "xfs",
            "--fsm-smb-host", "127.0.0.1",
            "--fsm-smb-share", "fpt",
            "--fsm-smb-user", env["FPT_SMB_USER"],
            "--fsm-smb-force-user", "root",
            "--fsm-smb-password-ref", "env:FPT_SMB_PASSWORD",
            "--agent-url", f"http://127.0.0.1:{agent_port}",
            "--gc-interval-secs", "0",
        ],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    for _ in range(200):
        try:
            rpc(port, "task.list", {})
            return proc
        except Exception:
            if proc.poll() is not None:
                print(proc.stdout.read())
                raise
            time.sleep(0.05)
    proc.kill()
    raise RuntimeError("server did not start")


def main() -> int:
    SOURCE.mkdir(parents=True, exist_ok=True)
    (SOURCE / "a.txt").write_text("hello")
    RUNTIME.mkdir(parents=True, exist_ok=True)
    AGENT_RUNTIME.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    if not env.get("FPT_SMB_PASSWORD"):
        raise RuntimeError("FPT_SMB_PASSWORD is not set")

    worker = Path("/tmp/fpt-running-crash/worker.sh")
    worker.write_text("#!/bin/sh\ntrap 'exit 0' TERM\nsleep 30\n")
    worker.chmod(0o755)

    agent_port = free_port()
    server_port = free_port()
    agent = subprocess.Popen(
        [
            AGENT, "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(AGENT_RUNTIME),
            "--max-scanners", "1",
            "--max-subtasks", "1",
            "--worker-exe", str(worker),
        ],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    for _ in range(200):
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{agent_port}/health", timeout=2)
            break
        except Exception:
            if agent.poll() is not None:
                raise
            time.sleep(0.05)
    else:
        agent.kill()
        raise RuntimeError("agent did not start")

    server = start_server(server_port, env, agent_port)
    created = rpc(
        server_port,
        "task.create_backup",
        {
            "source": str(SOURCE),
            "target": "/unused",
            "format": "common",
            "protection_id": "prot-1",
            "jobs": 1,
        },
    )
    if "result" not in created:
        raise RuntimeError(f"create failed: {created}")
    task_id = created["result"]["uuid"]
    for _ in range(200):
        snap = rpc(server_port, "task.get", {"uuid": task_id})
        if snap["result"]["state"] in ("starting", "running"):
            break
        time.sleep(0.05)
    else:
        raise RuntimeError(f"task did not start: {snap}")

    if str(MOUNT) not in Path("/proc/self/mountinfo").read_text():
        raise RuntimeError("volume was not mounted while task was running")

    server.kill()
    server.wait(timeout=10)
    agent.kill()
    agent.wait(timeout=10)

    server = start_server(server_port, env, agent_port)
    try:
        # The agent is down, but FSM startup reconciliation should run first.
        leases = urllib.request.urlopen(
            f"http://127.0.0.1:{server_port}/fsm/leases", timeout=10
        ).read().decode()
        leases = json.loads(leases)
        if len(leases) != 1 or leases[0]["state"] != "orphaned":
            raise RuntimeError(f"unexpected leases: {leases}")
        if str(MOUNT) in Path("/proc/self/mountinfo").read_text():
            raise RuntimeError("stale qcow2 mount survived restart")
        runtime_state = FSM_ROOT / ".fsm-runtime" / "qcow2.json"
        if runtime_state.exists() and runtime_state.read_text().strip() not in ("{}", ""):
            raise RuntimeError("runtime state was not cleaned")
        print("FSM running-crash recovery OK")
        return 0
    finally:
        server.terminate()
        try:
            server.wait(timeout=20)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
        print("server exit code:", server.returncode)
        print(server.stdout.read())


if __name__ == "__main__":
    raise SystemExit(main())
