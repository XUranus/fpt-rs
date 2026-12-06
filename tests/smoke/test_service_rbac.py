"""Smoke test: role-based service tokens (viewer/operator/admin)."""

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


def _call(port: int, method: str, path: str, token: str, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=data,
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
        method=method,
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.load(resp)
    except urllib.error.HTTPError as err:
        return err.code, None


@skip_unless_linux
def test_service_role_tokens(tmp_workspace: FptCli, fptbin: Path):
    fsm_bin = fptbin / bin_name("fpt-fsm")
    manager_bin = fptbin / bin_name("fpt-manager")
    if not fsm_bin.exists() or not manager_bin.exists():
        pytest.skip("fpt-fsm/fpt-manager binaries not built")

    fpt = tmp_workspace
    tokens = fpt.work_dir / "tokens.json"
    tokens.write_text(json.dumps({
        "tokens": [
            {"token": "viewer", "role": "viewer"},
            {"token": "operator", "role": "operator"},
            {"token": "admin", "role": "admin"},
        ]
    }))
    fsm_port, manager_port = _free_port(), _free_port()
    manager_audit = fpt.work_dir / "manager-audit.log"
    fsm_audit = fpt.work_dir / "fsm-audit.log"
    fsm_proc = subprocess.Popen([
        str(fsm_bin), "--host", "127.0.0.1", "--port", str(fsm_port),
        "--root", str(fpt.work_dir / "rbac_fsm"), "--state-dir",
        str(fpt.work_dir / "rbac_fsm_state"), "--tokens-file", str(tokens),
        "--audit-log", str(fsm_audit), "--gc-interval-secs", "0",
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    manager_proc = subprocess.Popen([
        str(manager_bin), "--host", "127.0.0.1", "--port", str(manager_port),
        "--pm-db", str(fpt.work_dir / "rbac_pm.sqlite"), "--tokens-file", str(tokens),
        "--audit-log", str(manager_audit),
        "--protect-server-url", "http://127.0.0.1:1", "--sla-tick-secs", "0",
    ], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for port, proc in ((fsm_port, fsm_proc), (manager_port, manager_proc)):
            for _ in range(200):
                try:
                    urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2)
                    break
                except Exception:
                    if proc.poll() is not None:
                        print(proc.stdout.read())
                        raise
                    time.sleep(0.05)
            else:
                raise AssertionError("service did not start")

        assert _call(manager_port, "GET", "/pm/hosts", "viewer")[0] == 200
        assert _call(manager_port, "POST", "/pm/hosts", "viewer", {"name": "x"})[0] == 403
        status, host = _call(
            manager_port, "POST", "/pm/hosts", "operator", {"name": "host", "agent_url": "http://127.0.0.1:1"}
        )
        assert status == 200, host
        assert _call(manager_port, "DELETE", f"/pm/hosts/{host['id']}", "operator")[0] == 403
        assert _call(manager_port, "DELETE", f"/pm/hosts/{host['id']}", "admin")[0] == 200

        assert _call(fsm_port, "GET", "/fsm/leases", "viewer")[0] == 200
        assert _call(fsm_port, "POST", "/fsm/leases", "viewer", {})[0] == 403

        manager_lines = manager_audit.read_text()
        assert '"role":"viewer"' in manager_lines
        assert '"role":"operator"' in manager_lines
        assert '"role":"admin"' in manager_lines
        assert '"status":403' in manager_lines
        assert '"role":"anonymous"' in manager_lines
        assert '"status":200' in fsm_audit.read_text()
    finally:
        for proc in (manager_proc, fsm_proc):
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
