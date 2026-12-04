"""Smoke test: cancel a running agent task and read its per-task log."""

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


def _post(url: str, body: dict):
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return json.load(resp)


def _rpc(port: int, method: str, params: dict) -> dict:
    return _post(
        f"http://127.0.0.1:{port}/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
    )


@skip_unless_linux
def test_cancel_running_agent_task(tmp_workspace: FptCli, fptbin: Path):
    server = fptbin / bin_name("fptserver")
    agent = fptbin / bin_name("fpt-agent")
    if not server.exists() or not agent.exists():
        pytest.skip("fptserver/fpt-agent binaries not built")

    fpt = tmp_workspace
    worker = fpt.work_dir / "sleep-worker.sh"
    worker.write_text("#!/bin/sh\necho per-task-log-marker\nsleep 30\n")
    worker.chmod(0o755)

    agent_port = _free_port()
    server_port = _free_port()
    agent_proc = subprocess.Popen(
        [
            str(agent), "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(fpt.work_dir / "agent_runtime"),
            "--max-scanners", "1",
            "--max-subtasks", "2",
            "--worker-exe", str(worker),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    server_proc = subprocess.Popen(
        [
            str(server),
            "--host", "127.0.0.1",
            "--port", str(server_port),
            "--runtime-dir", str(fpt.work_dir / "server_runtime"),
            "--agent-url", f"http://127.0.0.1:{agent_port}",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for _ in range(200):
            try:
                _rpc(server_port, "task.list", {})
                break
            except Exception:
                if server_proc.poll() is not None:
                    raise
                time.sleep(0.05)
        else:
            raise AssertionError("server did not start")

        created = _rpc(
            server_port,
            "task.create_scan",
            {
                "source": str(fpt.source_dir),
                "ctrl_dir": str(fpt.work_dir / "ctrl"),
                "meta_dir": str(fpt.work_dir / "meta"),
            },
        )
        assert "result" in created, created
        task_id = created["result"]["uuid"]

        for _ in range(200):
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("starting", "running"):
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"task did not start: {snapshot}")

        stopped = _rpc(server_port, "task.stop", {"uuid": task_id})
        assert "result" in stopped, stopped
        assert stopped["result"]["state"] in ("stopping", "stopped"), stopped

        for _ in range(400):
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("stopped", "killed", "failed", "completed"):
                assert state == "stopped", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("cancelled task did not stop")

        logs = urllib.request.urlopen(
            f"http://127.0.0.1:{server_port}/tasks/{task_id}/logs", timeout=10
        ).read().decode()
        assert "per-task-log-marker" in logs, logs
        assert "task cancelled" in logs or "finished" in logs, logs
    finally:
        for proc in (server_proc, agent_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
