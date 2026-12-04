"""Smoke test: ProtectServer prepares a copy through FSM, then agent backs up."""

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


def _get(port: int, path: str) -> dict:
    with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=5) as resp:
        return json.load(resp)


def _post(port: int, path: str, body: dict) -> dict:
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=5) as resp:
        return json.load(resp)


def _rpc(port: int, method: str, params: dict) -> dict:
    body = json.dumps(
        {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
    ).encode()
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/rpc",
        data=body,
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=5) as resp:
        return json.load(resp)


@skip_unless_linux
def test_server_fsm_allocates_and_retains_copy(tmp_workspace: FptCli, fptbin: Path):
    server = fptbin / bin_name("fptserver")
    agent = fptbin / bin_name("fpt-agent")
    if not server.exists() or not agent.exists():
        pytest.skip("fptserver/fpt-agent binaries not built")

    fpt = tmp_workspace
    (fpt.source_dir / "sub").mkdir(parents=True, exist_ok=True)
    (fpt.source_dir / "a.txt").write_text("hello")
    (fpt.source_dir / "sub" / "b.txt").write_text("world")

    port = _free_port()
    runtime = fpt.work_dir / "server_runtime"
    fsm_root = fpt.work_dir / "fsm_root"
    proc = subprocess.Popen(
        [
            str(server),
            "--host",
            "127.0.0.1",
            "--port",
            str(port),
            "--runtime-dir",
            str(runtime),
            "--fsm-root",
            str(fsm_root),
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        for _ in range(100):
            try:
                _rpc(port, "task.list", {})
                break
            except Exception:
                time.sleep(0.05)
        else:
            raise AssertionError("fptserver did not become ready")

        created = _rpc(
            port,
            "task.create_backup",
            {
                "source": str(fpt.source_dir),
                "target": "/unused-by-fsm",
                "format": "common",
                "protection_id": "prot-1",
                "jobs": 2,
            },
        )
        assert "result" in created, created
        task_id = created["result"]["uuid"]

        for _ in range(400):
            snapshot = _rpc(port, "task.get", {"uuid": task_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("backup task timed out")

        copies = list((fsm_root / "repos" / "prot-1").glob("COPY_COMMON_FULL_*"))
        assert len(copies) == 1, copies
        copy = copies[0]
        assert (copy / "D_REPO" / "a.txt").read_text() == "hello"
        assert (copy / "D_REPO" / "sub" / "b.txt").read_text() == "world"
        assert (copy / "manifest.json").exists()

        leases = _get(port, "/fsm/leases")
        assert len(leases) == 1, leases
        lease = leases[0]
        assert lease["state"] == "released", lease
        assert lease["copy_name"] == copy.name
        state_file = fsm_root / ".fsm" / "leases" / f"{lease['lease_id']}.json"
        assert state_file.exists(), state_file

        # Restart the server and verify the released lease is reloaded from disk.
        proc.terminate()
        proc.wait(timeout=10)
        proc = subprocess.Popen(
            [
                str(server),
                "--host",
                "127.0.0.1",
                "--port",
                str(port),
                "--runtime-dir",
                str(runtime),
                "--fsm-root",
                str(fsm_root),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        for _ in range(100):
            try:
                relaunched = _get(port, "/fsm/leases")
                break
            except Exception:
                time.sleep(0.05)
        else:
            raise AssertionError("fptserver did not restart")
        assert len(relaunched) == 1, relaunched
        assert relaunched[0]["lease_id"] == lease["lease_id"], relaunched
        assert relaunched[0]["state"] == "released", relaunched
        assert copy.exists()

        # Restore from the retained FSM copy through a read-only restore lease.
        restore_target = fpt.work_dir / "restored"
        restore_target.mkdir()
        restored = _rpc(
            port,
            "task.create_restore",
            {
                "copy_source": "/unused",
                "target": str(restore_target),
                "protection_id": "prot-1",
                "copy_name": lease["copy_name"],
                "jobs": 2,
            },
        )
        assert "result" in restored, restored
        restore_id = restored["result"]["uuid"]
        for _ in range(400):
            snapshot = _rpc(port, "task.get", {"uuid": restore_id})
            assert "result" in snapshot, snapshot
            state = snapshot["result"]["state"]
            if state in ("completed", "failed", "killed", "stopped"):
                assert state == "completed", snapshot
                break
            time.sleep(0.05)
        else:
            raise AssertionError("restore task timed out")
        assert (restore_target / "a.txt").read_text() == "hello"
        assert (restore_target / "sub" / "b.txt").read_text() == "world"

        for _ in range(200):
            current = _get(port, "/fsm/leases")
            restore_leases = [item for item in current if item["operation"] == "restore"]
            if restore_leases and restore_leases[0]["state"] == "released":
                break
            time.sleep(0.05)
        else:
            raise AssertionError(f"restore lease was not released: {current}")

        # Retention/GC API: set an immediate deadline, run GC, verify deletion.
        _post(port, f"/fsm/leases/{lease['lease_id']}/retention", {"retention_secs": 0})
        gc = _post(port, "/fsm/gc", {})
        assert lease["lease_id"] in gc["destroyed"], gc
        assert not copy.exists()
        assert _get(port, "/fsm/leases") == []
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
