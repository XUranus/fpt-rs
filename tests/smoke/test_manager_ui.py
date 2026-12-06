"""Smoke test: ProtectManager web UI, login sessions, and user RBAC."""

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


def _call(
    port: int,
    method: str,
    path: str,
    body: dict | None = None,
    token: str | None = None,
    raw: bool = False,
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
        if raw:
            return response.status, response.read().decode()
        return response.status, json.load(response)


@skip_unless_linux
def test_manager_ui_login_sessions_and_users(tmp_workspace: FptCli, fptbin: Path):
    manager_bin = fptbin / bin_name("fpt-manager")
    agent_bin = fptbin / bin_name("fpt-agent")
    root = Path(__file__).resolve().parents[2]
    ui_dir = root / "web" / "manager" / "dist"
    if not manager_bin.exists() or not agent_bin.exists():
        pytest.skip("fpt-manager/fpt-agent binaries not built")
    if not (ui_dir / "index.html").exists():
        pytest.skip("ProtectManager UI not built")

    fpt = tmp_workspace
    port, agent_port = _free_port(), _free_port()
    password = "test-admin-password"
    agent_proc = subprocess.Popen(
        [
            str(agent_bin), "serve",
            "--host", "127.0.0.1",
            "--port", str(agent_port),
            "--runtime-dir", str(fpt.work_dir / "agent_runtime"),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    proc = subprocess.Popen(
        [
            str(manager_bin),
            "--host", "127.0.0.1",
            "--port", str(port),
            "--pm-db", str(fpt.work_dir / "manager.sqlite"),
            "--admin-password", password,
            "--protect-server-url", "http://127.0.0.1:1",
            "--sla-tick-secs", "0",
            "--ui-dir", str(ui_dir),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for target_port, target_proc, name in (
            (agent_port, agent_proc, "agent"),
            (port, proc, "manager"),
        ):
            for _ in range(300):
                try:
                    _call(target_port, "GET", "/health")
                    break
                except Exception:
                    if target_proc.poll() is not None:
                        raise AssertionError(f"{name} failed: {target_proc.stdout.read()}")
                    time.sleep(0.05)
            else:
                raise AssertionError(f"{name} did not start")

        status, page = _call(port, "GET", "/hosts", raw=True)
        assert status == 200
        assert "<div id=\"root\"></div>" in page

        try:
            _call(port, "GET", "/api/pm/hosts")
            raise AssertionError("PM API was accessible without a session")
        except urllib.error.HTTPError as err:
            assert err.code == 401

        status, login = _call(
            port,
            "POST",
            "/api/auth/login",
            {"username": "admin", "password": password},
        )
        assert status == 200
        token = login["token"]
        assert login["user"]["role"] == "admin"

        status, me = _call(port, "GET", "/api/auth/me", token=token)
        assert status == 200
        assert me["username"] == "admin"

        status, host = _call(
            port,
            "POST",
            "/api/pm/hosts",
            {
                "name": "desktop",
                "address": "127.0.0.1",
                "agent_url": f"http://127.0.0.1:{agent_port}",
            },
            token=token,
        )
        assert status == 200
        assert host["name"] == "desktop"
        assert host["status"] == "online"

        try:
            _call(
                port,
                "POST",
                "/api/pm/hosts",
                {"name": "bad name!", "address": "999.1.1.1", "agent_url": "ftp://x"},
                token=token,
            )
            raise AssertionError("invalid host was accepted")
        except urllib.error.HTTPError as err:
            assert err.code == 400

        check = _call(port, "POST", f"/api/pm/hosts/{host['id']}/check", token=token)
        assert check[0] == 200
        assert check[1]["ok"] is True
        assert check[1]["status"] == "online"

        probe = _call(
            port,
            "POST",
            "/api/pm/agent/probe",
            {"agent_url": f"http://127.0.0.1:{agent_port}"},
            token=token,
        )
        assert probe[0] == 200
        assert probe[1]["ok"] is True

        try:
            _call(
                port,
                "POST",
                "/api/pm/agent/probe",
                {"agent_url": "ftp://127.0.0.1"},
                token=token,
            )
            raise AssertionError("invalid probe URL was accepted")
        except urllib.error.HTTPError as err:
            assert err.code == 400

        system = _call(port, "GET", "/api/pm/system", token=token)[1]
        assert system["mode"] == "standalone"
        assert system["hosts_online"] == 1

        status, protection = _call(
            port,
            "POST",
            "/api/pm/protections",
            {
                "host_id": host["id"],
                "name": "Documents",
                "source": "/tmp",
                "target": "",
                "format": "aggregated",
                "retention_secs": 604800,
                "enabled": True,
            },
            token=token,
        )
        assert status == 200
        assert protection["source"] == "/tmp"

        try:
            _call(
                port,
                "POST",
                "/api/pm/protections",
                {
                    "host_id": host["id"],
                    "name": "x",
                    "source": "relative/path",
                    "format": "zip",
                },
                token=token,
            )
            raise AssertionError("invalid protection was accepted")
        except urllib.error.HTTPError as err:
            assert err.code == 400

        try:
            _call(
                port,
                "POST",
                "/api/pm/slas",
                {"protection_id": protection["id"], "interval_secs": 10},
                token=token,
            )
            raise AssertionError("invalid schedule was accepted")
        except urllib.error.HTTPError as err:
            assert err.code == 400

        try:
            _call(
                port,
                "POST",
                "/api/pm/backups",
                {"host_id": host["id"], "source": "relative/path", "format": "zip"},
                token=token,
            )
            raise AssertionError("invalid manual backup was accepted")
        except urllib.error.HTTPError as err:
            assert err.code == 400

        status, sla = _call(
            port,
            "POST",
            "/api/pm/slas",
            {"protection_id": protection["id"], "interval_secs": 3600},
            token=token,
        )
        assert status == 200
        assert sla["interval_secs"] == 3600

        status, viewer = _call(
            port,
            "POST",
            "/api/pm/users",
            {
                "username": "viewer",
                "password": "viewer-password",
                "role": "viewer",
                "enabled": True,
            },
            token=token,
        )
        assert status == 200
        assert viewer["role"] == "viewer"

        _, viewer_login = _call(
            port,
            "POST",
            "/api/auth/login",
            {"username": "viewer", "password": "viewer-password"},
        )
        viewer_token = viewer_login["token"]
        assert _call(port, "GET", "/api/pm/hosts", token=viewer_token)[0] == 200
        try:
            _call(port, "POST", "/api/pm/hosts", {"name": "denied"}, token=viewer_token)
            raise AssertionError("viewer could create a host")
        except urllib.error.HTTPError as err:
            assert err.code == 403
        try:
            _call(port, "GET", "/api/pm/users", token=viewer_token)
            raise AssertionError("viewer could list users")
        except urllib.error.HTTPError as err:
            assert err.code == 403

        assert _call(port, "GET", "/pm/hosts", token=token)[0] == 200
        _call(port, "POST", "/api/auth/logout", token=viewer_token)
        try:
            _call(port, "GET", "/api/auth/me", token=viewer_token)
            raise AssertionError("logged-out session remained valid")
        except urllib.error.HTTPError as err:
            assert err.code == 401
    finally:
        for process in (proc, agent_proc):
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
