#!/usr/bin/env python3
"""End-to-end FSM qcow2+SMB test inside the server container."""

from __future__ import annotations

import json
import os
import signal
import socket
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

SERVER = "/opt/fpt/fptserver"
SOURCE = Path("/tmp/fpt-smoke/source")
FSM_ROOT = Path("/srv/fpt")
RUNTIME = Path("/tmp/fpt-smoke/runtime")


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


def get(port: int, path: str) -> object:
    with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=10) as resp:
        return json.load(resp)


def main() -> int:
    SOURCE.mkdir(parents=True, exist_ok=True)
    (SOURCE / "a.txt").write_text("hello")
    (SOURCE / "sub").mkdir(exist_ok=True)
    (SOURCE / "sub" / "b.txt").write_text("world")
    RUNTIME.mkdir(parents=True, exist_ok=True)

    port = free_port()
    env = os.environ.copy()
    env.setdefault("FPT_SMB_USER", "backup")
    if not env.get("FPT_SMB_PASSWORD"):
        raise RuntimeError("FPT_SMB_PASSWORD is not set")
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
    try:
        for _ in range(200):
            try:
                rpc(port, "task.list", {})
                break
            except Exception:
                if proc.poll() is not None:
                    raise
                time.sleep(0.05)
        else:
            raise RuntimeError("server did not start")

        created = rpc(
            port,
            "task.create_backup",
            {
                "source": str(SOURCE),
                "target": "/unused",
                "format": "common",
                "protection_id": "prot-1",
                "jobs": 2,
            },
        )
        if "result" not in created:
            raise RuntimeError(f"create failed: {created}")
        task_id = created["result"]["uuid"]
        for _ in range(1200):
            snap = rpc(port, "task.get", {"uuid": task_id})
            if "result" not in snap:
                raise RuntimeError(f"task.get failed: {snap}")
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
        copy_root = (
            FSM_ROOT / "mnt" / "prot-1" / "repos" / "prot-1" / leases[0]["copy_name"]
        )
        if (copy_root / "D_REPO" / "a.txt").read_text() != "hello":
            raise RuntimeError(f"missing copy data under {copy_root}")
        if (copy_root / "manifest.json").exists() is False:
            raise RuntimeError("manifest missing")
        print(f"FSM qcow2+SMB backup OK: {copy_root}")

        restore_target = Path("/tmp/fpt-smoke/restored")
        restore_target.mkdir(parents=True, exist_ok=True)
        restored = rpc(
            port,
            "task.create_restore",
            {
                "copy_source": "/unused",
                "target": str(restore_target),
                "protection_id": "prot-1",
                "copy_name": leases[0]["copy_name"],
                "jobs": 2,
            },
        )
        if "result" not in restored:
            raise RuntimeError(f"restore create failed: {restored}")
        restore_id = restored["result"]["uuid"]
        for _ in range(1200):
            snap = rpc(port, "task.get", {"uuid": restore_id})
            if "result" not in snap:
                raise RuntimeError(f"restore task.get failed: {snap}")
            state = snap["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                if state != "completed":
                    raise RuntimeError(f"restore failed: {snap}")
                break
            time.sleep(0.05)
        else:
            raise RuntimeError("restore timed out")
        if (restore_target / "a.txt").read_text() != "hello":
            raise RuntimeError("restored file mismatch")
        print(f"FSM qcow2+SMB restore OK: {restore_target}")
        return 0
    finally:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        print("server exit code:", proc.returncode)
        print(proc.stdout.read())
        mountinfo = Path("/proc/self/mountinfo").read_text()
        if "/srv/fpt/mnt/prot-1" in mountinfo:
            raise RuntimeError("FSM volume was not unmounted on shutdown")


if __name__ == "__main__":
    sys.exit(main())
