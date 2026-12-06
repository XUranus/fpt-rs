"""Smoke test: ProtectServer routes tasks to the Agent selected by PM."""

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


def _call(
    port: int,
    method: str,
    path: str,
    body: dict | None = None,
    token: str | None = None,
):
    data = None if body is None else json.dumps(body).encode()
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=data,
        headers=headers,
        method=method,
    )
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.load(response)


def _rpc(port: int, method: str, params: dict, token: str | None = None):
    return _call(
        port,
        "POST",
        "/rpc",
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
        token=token,
    )


def _wait_http(port: int, proc: subprocess.Popen, name: str) -> None:
    for _ in range(300):
        try:
            _call(port, "GET", "/health")
            return
        except Exception:
            if proc.poll() is not None:
                raise AssertionError(f"{name} failed: {proc.stdout.read()}")
            time.sleep(0.05)
    raise AssertionError(f"{name} did not start")


def _wait_task(server_port: int, task_id: str, token: str) -> None:
    for _ in range(1200):
        snapshot = _rpc(server_port, "task.get", {"uuid": task_id}, token=token)
        state = snapshot["result"]["state"]
        if state in ("completed", "failed", "killed", "stopped"):
            assert state == "completed", snapshot
            return
        time.sleep(0.05)
    raise AssertionError("task timed out")


def _agent_task_ids(agent_port: int) -> set[str]:
    tasks = _call(agent_port, "GET", "/tasks")
    return {task["uuid"] for task in tasks}


@skip_unless_linux
def test_pm_routes_backup_to_selected_agent(tmp_workspace: FptCli, fptbin: Path):
    fsm_bin = fptbin / bin_name("fpt-fsm")
    server_bin = fptbin / bin_name("fptserver")
    manager_bin = fptbin / bin_name("fpt-manager")
    agent_bin = fptbin / bin_name("fpt-agent")
    if not all(path.exists() for path in (fsm_bin, server_bin, manager_bin, agent_bin)):
        pytest.skip("split service binaries not built")

    fpt = tmp_workspace
    fpt.source_dir.mkdir(parents=True, exist_ok=True)
    (fpt.source_dir / "agent-a.txt").write_text("from agent a")
    source_b = fpt.work_dir / "source-b"
    source_b.mkdir(parents=True)
    (source_b / "agent-b.txt").write_text("from agent b")

    fsm_port, server_port, manager_port = _free_port(), _free_port(), _free_port()
    agent_a_port, agent_b_port = _free_port(), _free_port()
    rpc_token = "multi-rpc-token"
    manager_token = "multi-manager-token"
    fsm_root = fpt.work_dir / "multi_fsm"

    fsm_proc = subprocess.Popen(
        [
            str(fsm_bin), "--host", "127.0.0.1", "--port", str(fsm_port),
            "--root", str(fsm_root), "--state-dir", str(fpt.work_dir / "multi_fsm_state"),
            "--token", "fsm-token", "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    server_proc = subprocess.Popen(
        [
            str(server_bin), "--host", "127.0.0.1", "--port", str(server_port),
            "--runtime-dir", str(fpt.work_dir / "multi_server_runtime"),
            "--fsm-url", f"http://127.0.0.1:{fsm_port}", "--fsm-token", "fsm-token",
            "--rpc-token", rpc_token, "--gc-interval-secs", "0",
        ],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    manager_proc = subprocess.Popen(
        [
            str(manager_bin), "--host", "127.0.0.1", "--port", str(manager_port),
            "--pm-db", str(fpt.work_dir / "multi_pm.sqlite"), "--token", manager_token,
            "--protect-server-url", f"http://127.0.0.1:{server_port}",
            "--protect-server-token", rpc_token, "--sla-tick-secs", "0",
        ],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    agents = []
    for port, name in ((agent_a_port, "a"), (agent_b_port, "b")):
        agents.append(subprocess.Popen(
            [
                str(agent_bin), "serve", "--host", "127.0.0.1", "--port", str(port),
                "--runtime-dir", str(fpt.work_dir / f"multi_agent_{name}"),
            ],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        ))

    try:
        for name, port, proc in (
            ("fsm", fsm_port, fsm_proc),
            ("server", server_port, server_proc),
            ("manager", manager_port, manager_proc),
            ("agent-a", agent_a_port, agents[0]),
            ("agent-b", agent_b_port, agents[1]),
        ):
            _wait_http(port, proc, name)

        host_a = _call(
            manager_port,
            "POST",
            "/pm/hosts",
            {"name": "agent-a", "address": "127.0.0.1", "agent_url": f"http://127.0.0.1:{agent_a_port}"},
            token=manager_token,
        )
        host_b = _call(
            manager_port,
            "POST",
            "/pm/hosts",
            {"name": "agent-b", "address": "127.0.0.1", "agent_url": f"http://127.0.0.1:{agent_b_port}"},
            token=manager_token,
        )
        assert host_a["status"] == "online"
        assert host_b["status"] == "online"

        created_a = _call(
            manager_port,
            "POST",
            "/pm/backups",
            {
                "host_id": host_a["id"],
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "retention_secs": 0,
            },
            token=manager_token,
        )
        task_a = created_a["uuid"]
        _wait_task(server_port, task_a, rpc_token)
        assert task_a in _agent_task_ids(agent_a_port), "task A was not routed to agent A"
        assert task_a not in _agent_task_ids(agent_b_port), "task A leaked to agent B"

        created_b = _call(
            manager_port,
            "POST",
            "/pm/backups",
            {
                "host_id": host_b["id"],
                "source": str(source_b),
                "target": "/unused",
                "format": "common",
                "retention_secs": 0,
            },
            token=manager_token,
        )
        task_b = created_b["uuid"]
        _wait_task(server_port, task_b, rpc_token)
        assert task_b in _agent_task_ids(agent_b_port), "task B was not routed to agent B"
        assert task_b not in _agent_task_ids(agent_a_port), "task B leaked to agent A"

        protection = _call(
            manager_port,
            "POST",
            "/pm/protections",
            {
                "host_id": host_a["id"],
                "name": "routed-protection",
                "source": str(fpt.source_dir),
                "target": "/unused",
                "format": "common",
                "retention_secs": 0,
                "enabled": True,
            },
            token=manager_token,
        )
        created_protection = _call(
            manager_port,
            "POST",
            f"/pm/protections/{protection['id']}/backup",
            token=manager_token,
        )
        task_protection = created_protection["uuid"]
        _wait_task(server_port, task_protection, rpc_token)
        assert task_protection in _agent_task_ids(agent_a_port)
        assert task_protection not in _agent_task_ids(agent_b_port)

        jobs = _call(manager_port, "GET", "/pm/jobs", token=manager_token)
        assert {job["id"] for job in jobs} >= {task_a, task_b, task_protection}
    finally:
        for proc in (manager_proc, server_proc, fsm_proc, *agents):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
