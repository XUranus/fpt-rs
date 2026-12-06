"""Smoke test: standalone fpt-fsm + fptserver + fpt-manager."""

from __future__ import annotations

import json
import socket
import subprocess
import time
import urllib.error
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


def _rpc(port: int, method: str, params: dict, token: str | None = None) -> dict:
    return _request(
        port,
        "POST",
        "/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
        token=token,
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
    fsm_token = "split-fsm-token"
    rpc_token = "split-rpc-token"
    fsm_port, server_port, manager_port = _free_port(), _free_port(), _free_port()
    agent_port = _free_port()
    agent_proc = subprocess.Popen(
        [
            str(agent_bin),
            "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(fpt.work_dir / "split_agent_runtime"),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    fsm_root = fpt.work_dir / "split_fsm"
    fsm_proc = subprocess.Popen(
        [
            str(fsm_bin),
            "--host", "127.0.0.1",
            "--port", str(fsm_port),
            "--root", str(fsm_root),
            "--state-dir", str(fpt.work_dir / "split_fsm_state"),
            "--token", fsm_token,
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
            "--fsm-token", fsm_token,
            "--rpc-token", rpc_token,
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
            "--protect-server-token", rpc_token,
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
            ("agent", agent_port, agent_proc),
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

        try:
            _request(fsm_port, "GET", "/fsm/leases")
            raise AssertionError("FSM endpoint was accessible without a token")
        except urllib.error.HTTPError as err:
            assert err.code == 401, err
        try:
            _rpc(server_port, "task.list", {})
            raise AssertionError("ProtectServer RPC was accessible without a token")
        except urllib.error.HTTPError as err:
            assert err.code == 401, err

        host = _request(
            manager_port,
            "POST",
            "/pm/hosts",
            {
                "name": "agent-1",
                "address": "127.0.0.1",
                "agent_url": f"http://127.0.0.1:{agent_port}",
            },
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
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id}, token=rpc_token)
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

        manual = _request(
            manager_port,
            "POST",
            "/pm/backups",
            {
                "host_id": host["id"],
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "retention_secs": 0,
                "verify": True,
            },
            token=token,
        )
        assert "uuid" in manual, manual
        manual_id = manual["uuid"]
        for _ in range(1200):
            snapshot = _rpc(server_port, "task.get", {"uuid": manual_id}, token=rpc_token)
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot["result"].get("message")
                break
            time.sleep(0.05)
        else:
            raise AssertionError("manual backup task timed out")

        for _ in range(200):
            jobs = _request(manager_port, "GET", "/pm/jobs", token=token)
            job = next((job for job in jobs if job["id"] == manual_id), None)
            if job and job["state"] == "completed":
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"PM manual job not completed: {jobs}")
        assert job["protection_id"] == "", job
    finally:
        for proc in (manager_proc, server_proc, fsm_proc, agent_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
