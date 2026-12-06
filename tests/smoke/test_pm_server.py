"""Smoke test: ProtectManager REST, manual protection backup, and SLA trigger."""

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


def _rpc(port: int, method: str, params: dict) -> dict:
    return _request(
        port,
        "POST",
        "/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
    )


def _wait_task(port: int, task_id: str) -> dict:
    for _ in range(1200):
        snap = _rpc(port, "task.get", {"uuid": task_id})
        if "result" not in snap:
            raise AssertionError(f"task.get failed: {snap}")
        state = snap["result"]["state"]
        if state in ("completed", "failed", "killed", "stopped"):
            assert state == "completed", snap
            return snap["result"]
        time.sleep(0.05)
    raise AssertionError("task timed out")


@skip_unless_linux
def test_pm_hosts_protections_jobs_and_sla(tmp_workspace: FptCli, fptbin: Path):
    server = fptbin / bin_name("fptserver")
    agent = fptbin / bin_name("fpt-agent")
    if not server.exists() or not agent.exists():
        pytest.skip("fptserver/fpt-agent binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "sub").mkdir(parents=True, exist_ok=True)
    (fpt.source_dir / "a.txt").write_text("hello")
    (fpt.source_dir / "sub" / "b.txt").write_text("world")

    port, agent_port = _free_port(), _free_port()
    agent_proc = subprocess.Popen(
        [
            str(agent), "serve", "--host", "127.0.0.1", "--port", str(agent_port),
            "--runtime-dir", str(fpt.work_dir / "pm_agent_runtime"),
        ],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    token = "test-pm-token"
    runtime = fpt.work_dir / "pm_runtime"
    fsm_root = fpt.work_dir / "pm_fsm"
    pm_db = fpt.work_dir / "pm.sqlite"
    proc = subprocess.Popen(
        [
            str(server),
            "--host", "127.0.0.1",
            "--port", str(port),
            "--runtime-dir", str(runtime),
            "--fsm-root", str(fsm_root),
            "--pm-db", str(pm_db),
            "--pm-token", token,
            "--gc-interval-secs", "0",
            "--sla-tick-secs", "1",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for target_port, target_proc, name in (
            (port, proc, "server"),
            (agent_port, agent_proc, "agent"),
        ):
            for _ in range(200):
                try:
                    _request(target_port, "GET", "/health")
                    break
                except Exception:
                    if target_proc.poll() is not None:
                        raise AssertionError(f"{name} failed: {target_proc.stdout.read()}")
                    time.sleep(0.05)
            else:
                raise AssertionError(f"{name} did not start")

        try:
            _request(port, "GET", "/pm/hosts")
            raise AssertionError("PM endpoint was accessible without a token")
        except urllib.error.HTTPError as err:
            assert err.code == 401, err

        host = _request(
            port,
            "POST",
            "/pm/hosts",
            {"name": "agent-1", "address": "127.0.0.1",
             "agent_url": f"http://127.0.0.1:{agent_port}"},
            token=token,
        )
        protection = _request(
            port,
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
        assert _request(port, "GET", "/pm/protections", token=token)[0]["id"] == protection["id"]

        manual = _request(
            port,
            "POST",
            f"/pm/protections/{protection['id']}/backup",
            token=token,
        )
        manual_id = manual["uuid"]
        _wait_task(port, manual_id)

        for _ in range(100):
            jobs = _request(port, "GET", "/pm/jobs", token=token)
            manual_jobs = [job for job in jobs if job["id"] == manual_id]
            if manual_jobs and manual_jobs[0]["state"] == "completed":
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"PM job not completed: {jobs}")

        sla = _request(
            port,
            "POST",
            "/pm/slas",
            {
                "protection_id": protection["id"],
                "interval_secs": 3600,
                "enabled": True,
                "start_immediately": True,
            },
            token=token,
        )
        for _ in range(400):
            jobs = _request(port, "GET", "/pm/jobs", token=token)
            completed = [
                job for job in jobs
                if job["protection_id"] == protection["id"] and job["state"] == "completed"
            ]
            if len(completed) >= 2:
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"SLA did not run a second backup: {jobs}")

        updated = _request(
            port,
            "PUT",
            f"/pm/slas/{sla['id']}",
            {"interval_secs": 7200, "enabled": True},
            token=token,
        )
        assert updated["interval_secs"] == 7200

        copies = list((fsm_root / "repos" / protection["id"]).glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 2, copies

        restore_target = fpt.work_dir / "pm_restored"
        restore_target.mkdir()
        restored = _rpc(
            port,
            "task.create_restore",
            {
                "copy_source": "/unused",
                "target": str(restore_target),
                "protection_id": protection["id"],
                "copy_name": copies[0].name,
                "jobs": 1,
            },
        )
        assert "result" in restored, restored
        restore_id = restored["result"]["uuid"]
        for _ in range(1200):
            snapshot = _rpc(port, "task.get", {"uuid": restore_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("PM restore task timed out")
        jobs = _request(port, "GET", "/pm/jobs", token=token)
        assert any(job["kind"] == "restore" and job["id"] == restore_id for job in jobs), jobs
    finally:
        for process in (proc, agent_proc):
            process.terminate()
            try:
                process.wait(timeout=20)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
