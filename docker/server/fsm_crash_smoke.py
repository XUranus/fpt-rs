#!/usr/bin/env python3
"""Crash recovery smoke: leave qcow2 runtime resources behind, then reconcile."""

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
SOURCE = Path("/tmp/fpt-crash-smoke/source")
FSM_ROOT = Path("/srv/fpt-crash")
RUNTIME = Path("/tmp/fpt-crash-smoke/runtime")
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


def get(port: int, path: str):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=10) as resp:
        return json.load(resp)


def start(port: int, env: dict) -> subprocess.Popen:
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
    env = os.environ.copy()
    if not env.get("FPT_SMB_PASSWORD"):
        raise RuntimeError("FPT_SMB_PASSWORD is not set")

    port = free_port()
    proc = start(port, env)
    created = rpc(
        port,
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
    for _ in range(1200):
        snap = rpc(port, "task.get", {"uuid": task_id})
        state = snap["result"]["state"]
        if state in ("completed", "failed", "killed", "stopped"):
            if state != "completed":
                raise RuntimeError(f"backup failed: {snap}")
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("backup timed out")

    leases = get(port, "/fsm/leases")
    if len(leases) != 1 or leases[0]["state"] != "released":
        raise RuntimeError(f"unexpected leases: {leases}")
    if str(MOUNT) not in Path("/proc/self/mountinfo").read_text():
        raise RuntimeError("volume was not mounted before crash")

    # Simulate a server crash: leave the mount, NBD device, and export state.
    proc.kill()
    proc.wait(timeout=10)

    proc = start(port, env)
    try:
        leases = get(port, "/fsm/leases")
        if len(leases) != 1 or leases[0]["state"] != "released":
            raise RuntimeError(f"lease not recovered: {leases}")
        if str(MOUNT) in Path("/proc/self/mountinfo").read_text():
            raise RuntimeError("stale qcow2 mount was not cleaned up")
        runtime_state = FSM_ROOT / ".fsm-runtime" / "qcow2.json"
        if runtime_state.exists() and runtime_state.read_text().strip() not in ("{}", ""):
            raise RuntimeError(f"runtime state was not cleaned: {runtime_state.read_text()}")
        print("FSM crash recovery OK")
        return 0
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=20)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        print("server exit code:", proc.returncode)
        print(proc.stdout.read())


if __name__ == "__main__":
    raise SystemExit(main())
