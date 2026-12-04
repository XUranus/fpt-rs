"""Smoke test: ProtectServer submits tasks to a long-lived fpt-agent scheduler."""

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


def _get(url: str):
    with urllib.request.urlopen(url, timeout=10) as resp:
        return json.load(resp)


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
def test_server_uses_agent_daemon(tmp_workspace: FptCli, fptbin: Path):
    server = fptbin / bin_name("fptserver")
    agent = fptbin / bin_name("fpt-agent")
    if not server.exists() or not agent.exists():
        pytest.skip("fptserver/fpt-agent binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "sub").mkdir(parents=True, exist_ok=True)
    (fpt.source_dir / "a.txt").write_text("hello")
    (fpt.source_dir / "sub" / "b.txt").write_text("world")

    agent_port = _free_port()
    server_port = _free_port()
    agent_runtime = fpt.work_dir / "agent_runtime"
    server_runtime = fpt.work_dir / "server_runtime"
    fsm_root = fpt.work_dir / "agent_fsm"
    agent_proc = subprocess.Popen(
        [
            str(agent),
            "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(agent_runtime),
            "--max-scanners", "1",
            "--max-subtasks", "1",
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
            "--runtime-dir", str(server_runtime),
            "--fsm-root", str(fsm_root),
            "--agent-url", f"http://127.0.0.1:{agent_port}",
            "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for _ in range(200):
            try:
                _get(f"http://127.0.0.1:{agent_port}/health")
                break
            except Exception:
                if agent_proc.poll() is not None:
                    raise
                time.sleep(0.05)
        else:
            raise AssertionError("agent did not start")
        for _ in range(200):
            try:
                _get(f"http://127.0.0.1:{server_port}/health")
                break
            except Exception:
                if server_proc.poll() is not None:
                    raise
                time.sleep(0.05)
        else:
            raise AssertionError("server did not start")

        created = _rpc(
            server_port,
            "task.create_backup",
            {
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "protection_id": "prot-1",
                "jobs": 1,
            },
        )
        assert "result" in created, created
        task_id = created["result"]["uuid"]
        for _ in range(1200):
            snapshot = _rpc(server_port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("backup timed out")

        copies = list((fsm_root / "repos" / "prot-1").glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 1, copies
        assert (copies[0] / "D_REPO" / "a.txt").read_text() == "hello"

        logs = urllib.request.urlopen(
            f"http://127.0.0.1:{server_port}/tasks/{task_id}/logs", timeout=10
        ).read().decode()
        assert "finished" in logs, logs
    finally:
        for proc in (server_proc, agent_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
