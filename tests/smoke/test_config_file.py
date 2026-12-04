"""Smoke test: JSON config file expansion for service binaries."""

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


def _health(port: int) -> None:
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2):
        pass


@skip_unless_linux
def test_service_config_files(tmp_workspace: FptCli, fptbin: Path):
    fsm_bin = fptbin / bin_name("fpt-fsm")
    manager_bin = fptbin / bin_name("fpt-manager")
    agent_bin = fptbin / bin_name("fpt-agent")
    if not all(p.exists() for p in (fsm_bin, manager_bin, agent_bin)):
        pytest.skip("service binaries not built")

    fpt = tmp_workspace
    fsm_port, manager_port, agent_port = _free_port(), _free_port(), _free_port()

    fsm_config = fpt.work_dir / "fsm.json"
    fsm_config.write_text(json.dumps({
        "host": "127.0.0.1",
        "port": fsm_port,
        "root": str(fpt.work_dir / "cfg_fsm"),
        "state_dir": str(fpt.work_dir / "cfg_fsm_state"),
        "token": "fsm-token",
        "audit_log": str(fpt.work_dir / "fsm-audit.log"),
        "gc_interval_secs": 0,
    }))
    manager_config = fpt.work_dir / "manager.json"
    manager_config.write_text(json.dumps({
        "host": "127.0.0.1",
        "port": manager_port,
        "pm_db": str(fpt.work_dir / "cfg_pm.sqlite"),
        "token": "pm-token",
        "protect_server_url": "http://127.0.0.1:1",
        "sla_tick_secs": 0,
    }))
    agent_config = fpt.work_dir / "agent.json"
    agent_config.write_text(json.dumps({
        "host": "127.0.0.1",
        "port": agent_port,
        "runtime_dir": str(fpt.work_dir / "cfg_agent"),
        "max_scanners": 1,
        "max_subtasks": 1,
    }))

    fsm_proc = subprocess.Popen([str(fsm_bin), "--config", str(fsm_config)],
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    manager_proc = subprocess.Popen([str(manager_bin), "--config", str(manager_config)],
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    agent_proc = subprocess.Popen([str(agent_bin), "serve", "--config", str(agent_config)],
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for name, port, proc in (("fsm", fsm_port, fsm_proc),
                                 ("manager", manager_port, manager_proc),
                                 ("agent", agent_port, agent_proc)):
            for _ in range(200):
                try:
                    _health(port)
                    break
                except Exception:
                    if proc.poll() is not None:
                        print(proc.stdout.read())
                        raise
                    time.sleep(0.05)
            else:
                raise AssertionError(f"{name} did not start from config file")

        req = urllib.request.Request(
            f"http://127.0.0.1:{fsm_port}/fsm/leases",
            headers={"Authorization": "Bearer fsm-token"},
        )
        with urllib.request.urlopen(req, timeout=5) as response:
            assert json.load(response) == []
        assert (fpt.work_dir / "fsm-audit.log").exists()

        req = urllib.request.Request(
            f"http://127.0.0.1:{manager_port}/pm/hosts",
            headers={"Authorization": "Bearer pm-token"},
        )
        with urllib.request.urlopen(req, timeout=5) as response:
            assert json.load(response) == []
    finally:
        for proc in (agent_proc, manager_proc, fsm_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
