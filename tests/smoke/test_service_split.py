"""Smoke test: standalone fpt-fsm + fptserver + fpt-manager."""

from __future__ import annotations

import json
import socket
import subprocess
import time
import urllib.request
from pathlib import Path

import pytest

from _platform import bin_name, skip_unless_linux
from framework import FptCli


def _free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _request(port: int, method: str, path: str, body: dict | None = None, token: str | None = None):
    data = None if body is None else json.dumps(body).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=data,
        headers=headers,
        method=method,
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.load(resp)


def _rpc(port: int, method: str, params: dict) -> dict:
    return _request(
        port,
        "POST",
        "/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
    )


@skip_unless_linux
def test_split_services_backup(tmp_workspace: FptCli, fptbin: Path):
    fsm_bin = fptbin / bin_name("fpt-fsm")
    server_bin = fptbin / bin_name("fptserver")
    manager_bin = fptbin / bin_name("fpt-manager")
    agent_bin = fptbin / bin_name("fpt-agent")
    if not all(path.exists() for path in (fsm_bin, server_bin, manager_bin, agent_bin)):
        pytest.skip("split service binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "a.txt").write_text("hello")
    token = "split-token"
    fsm_port, server_port, manager_port = _free_port(), _free_port(), _free_port()
    fsm_root = fpt.work_dir / "split_fsm"
    fsm_proc = subprocess.Popen(
        [
            str(fsm_bin),
            "--host", "127.0.0.1",
            "--port", str(fsm_port),
            "--root", str(fsm_root),
            "--state-dir", str(fpt.work_dir / "split_fsm_state"),
            "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    server_proc = subprocess.Popen(
        [
            str(server_bin),
            "--host", "127.0.0.1",
            "--port", str(server_port),
            "--runtime-dir", str(fpt.work_dir / "split_server_runtime"),
            "--fsm-url", f"http://127.0.0.1:{fsm_port}",
            "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    manager_proc = subprocess.Popen(
        [
            str(manager_bin),
            "--host", "127.0.0.1",
            "--port", str(manager_port),
            "--pm-db", str(fpt.work_dir / "split_pm.sqlite"),
            "--token", token,
            "--protect-server-url", f"http://127.0.0.1:{server_port}",
            "--sla-tick-secs", "0",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for name, port, proc in (
            ("fsm", fsm_port, fsm_proc),
            ("server", server_port, server_proc),
            ("manager", manager_port, manager_proc),
        ):
            for _ in range(200):
                try:
                    _request(port, "GET", "/health")
                    break
                except Exception:
                    if proc.poll() is not None:
                        print(proc.stdout.read())
                        raise
                    time.sleep(0.05)
            else:
                raise AssertionError(f"{name} did not start")

        host = _request(
            manager_port,
            "POST",
            "/pm/hosts",
            {"name": "agent-1", "address": "127.0.0.1", "agent_url": ""},
            token=token,
        )
        protection = _request(
            manager_port,
            "POST",
            "/pm/protections",
            {
                "host_id": host["id"],
                "name": "data",
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "retention_secs": 0,
            },
            token=token,
        )
        created = _request(
            manager_port,
            "POST",
            f"/pm/protections/{protection['id']}/backup",
            token=token,
        )
        assert "uuid" in created, created
        task_id = created["uuid"]

        for _ in range(1200):
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("split backup timed out")

        copies = list((fsm_root / "repos" / protection["id"]).glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 1, copies
        assert (copies[0] / "D_REPO" / "a.txt").read_text() == "hello"

        for _ in range(200):
            jobs = _request(manager_port, "GET", "/pm/jobs", token=token)
            job = next((job for job in jobs if job["id"] == task_id), None)
            if job and job["state"] == "completed":
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"PM job not completed: {jobs}")
    finally:
        for proc in (manager_proc, server_proc, fsm_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
